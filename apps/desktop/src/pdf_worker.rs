use std::{
    error::Error,
    fs,
    io::{self, Read as _, Write as _},
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use vibex_content::{
    ContentResourceMetrics, PdfCancellationToken, PdfDocumentController, PdfDocumentMetadata,
    PdfPageBitmap, PdfViewportRequest, PdfiumEngine, read_pdf_source,
};
use vibex_core::{VibexError, VibexResult};

const PDF_WORKER_SCHEMA_VERSION: &str = "pdf-worker-once.v1";
pub const PDF_WORKER_CACHE_PAGE_LIMIT: usize = 4;
pub const PDF_WORKER_CACHE_BUDGET_BYTES: usize = 48 * 1024 * 1024;
pub const PDF_WORKER_TIMEOUT: Duration = Duration::from_secs(15);
const PDF_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(10);
static PDF_WORKER_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);
static PDF_WORKER_ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_PDF_WORKER_TEMP_ATTEMPTS: usize = 64;
const MAX_PDF_WORKER_REPORT_BYTES: usize = 4 * 1024 * 1024;
const MAX_PDF_WORKER_PAGE_BYTES: usize = 128 * 1024 * 1024;
const MAX_PDF_WORKER_TOTAL_PAGE_BYTES: usize = 512 * 1024 * 1024;

fn open_regular_file_nofollow_nonblock(path: &Path) -> io::Result<(fs::File, fs::Metadata)> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "PDF worker output must be a regular file",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "PDF worker output must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (meta.dev(), meta.ino()) != (lstat.dev(), lstat.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "PDF worker output changed during open",
            ));
        }
    }
    Ok((file, meta))
}

fn read_regular_file_nofollow_bounded(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let (file, meta) = open_regular_file_nofollow_nonblock(path)?;
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PDF worker output exceeded maximum byte budget",
        ));
    }
    let initial_cap = meta.len().min(max_bytes as u64).min(1024 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PDF worker output exceeded maximum byte budget",
        ));
    }
    Ok(bytes)
}

fn create_unique_private_temp(
    dir: &Path,
    file_name: &str,
    seq_counter: &AtomicU64,
) -> std::io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    for _ in 0..MAX_PDF_WORKER_TEMP_ATTEMPTS {
        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary PDF worker file in {}",
            dir.display()
        ),
    ))
}

fn rename_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_bytes_atomic_with_seq(
    path: &Path,
    bytes: &[u8],
    seq_counter: &AtomicU64,
) -> std::io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "PDF worker output path must include a file name",
            )
        })?;
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (tmp_path, mut file) = create_unique_private_temp(dir, &file_name, seq_counter)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_bytes_atomic_with_seq(path, bytes, &PDF_WORKER_ATOMIC_SEQ)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfWorkerDisposition {
    CleanExit,
    Cancelled,
    TimedOut,
    Crashed,
    ProtocolFailure,
}

#[derive(Debug, Clone)]
pub struct PdfWorkerFailure {
    pub code: String,
    pub message: String,
}

impl From<VibexError> for PdfWorkerFailure {
    fn from(error: VibexError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

#[derive(Debug)]
pub struct IsolatedPdfSuccess {
    pub metadata: PdfDocumentMetadata,
    pub pages: Vec<PdfPageBitmap>,
}

#[derive(Debug)]
pub struct IsolatedPdfExecution {
    pub result: Result<IsolatedPdfSuccess, PdfWorkerFailure>,
    pub disposition: PdfWorkerDisposition,
    pub last_worker_resources: ContentResourceMetrics,
    pub child_started: bool,
    pub child_reaped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfWorkerFaultMode {
    None,
    Crash,
    Hang,
}

impl PdfWorkerFaultMode {
    fn label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Crash => "crash",
            Self::Hang => "hang",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::None),
            "crash" => Some(Self::Crash),
            "hang" => Some(Self::Hang),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfWorkerFileReport {
    schema_version: String,
    status: String,
    metadata: Option<PdfDocumentMetadata>,
    pages: Vec<PdfWorkerPageFile>,
    resources: ContentResourceMetrics,
    error: Option<PdfWorkerFileError>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfWorkerPageFile {
    page_index: usize,
    width: u32,
    height: u32,
    rgba_bytes: usize,
    file_name: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PdfWorkerFileError {
    code: String,
    message: String,
}

fn non_empty_absolute_env_path(raw: std::ffi::OsString) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    if raw.to_str().is_some_and(|text| text.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

fn pdf_worker_temp_base_dir_from(
    tmpdir_env: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    if let Some(tmpdir) = tmpdir_env.and_then(non_empty_absolute_env_path) {
        return tmpdir;
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_env_path) {
        let home_tmp = home.join("tmp");
        if home_tmp.is_dir() {
            return home_tmp;
        }
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        if builder.create(&home_tmp).is_ok() && home_tmp.is_dir() {
            return home_tmp;
        }
    }
    fallback_temp
}

fn pdf_worker_temp_base_dir() -> PathBuf {
    #[cfg(windows)]
    let home_env = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));

    pdf_worker_temp_base_dir_from(std::env::var_os("TMPDIR"), home_env, std::env::temp_dir())
}

struct PdfWorkerTempDir(PathBuf);

impl PdfWorkerTempDir {
    fn create() -> std::io::Result<Self> {
        Self::create_in(&pdf_worker_temp_base_dir())
    }

    fn create_in(base_dir: &Path) -> std::io::Result<Self> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let counter = PDF_WORKER_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = base_dir.join(format!(
            "vibex-pdf-worker-{}-{timestamp}-{counter}",
            std::process::id()
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o700)) {
                let _ = fs::remove_dir_all(&path);
                return Err(error);
            }
        }
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PdfWorkerTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_isolated_pdf_request(
    library_path: &Path,
    document_path: &Path,
    generation: u64,
    page_index: usize,
    target_width: u16,
    timeout: Duration,
    cancellation: &PdfCancellationToken,
    fault_mode: PdfWorkerFaultMode,
) -> IsolatedPdfExecution {
    let default_resources = released_worker_resources();
    let temporary = match PdfWorkerTempDir::create() {
        Ok(temporary) => temporary,
        Err(_) => {
            return failed_execution(
                "pdf_worker_temp_failed",
                "PDF worker temporary storage could not be created",
                PdfWorkerDisposition::ProtocolFailure,
                default_resources,
                false,
            );
        }
    };
    let report_path = temporary.path().join("report.json");
    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(_) => {
            return failed_execution(
                "pdf_worker_executable_unavailable",
                "PDF worker executable could not be resolved",
                PdfWorkerDisposition::ProtocolFailure,
                default_resources,
                false,
            );
        }
    };
    let mut command = Command::new(executable);
    command
        .arg("--native-content-pdf-worker-once")
        .arg(library_path)
        .arg(document_path)
        .arg(generation.to_string())
        .arg(page_index.to_string())
        .arg(target_width.to_string())
        .arg(temporary.path())
        .arg(&report_path)
        .arg(fault_mode.label())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    vibex_core::process_environment::apply_windows_no_window(&mut command);
    let mut child =
        match vibex_core::process_environment::spawn_std_command_with_parent_death_signal(command) {
            Ok(child) => child,
            Err(_) => {
                return failed_execution(
                    "pdf_worker_spawn_failed",
                    "PDF worker process could not be started",
                    PdfWorkerDisposition::Crashed,
                    default_resources,
                    false,
                );
            }
        };

    let started = Instant::now();
    let exit_status = loop {
        if cancellation.is_cancelled() {
            reap_child(&mut child, true);
            return failed_execution(
                "pdf_render_cancelled",
                "PDF page rendering was cancelled",
                PdfWorkerDisposition::Cancelled,
                default_resources,
                true,
            );
        }
        if started.elapsed() >= timeout {
            reap_child(&mut child, true);
            return failed_execution(
                "pdf_worker_timeout",
                "PDF worker exceeded the native operation deadline",
                PdfWorkerDisposition::TimedOut,
                default_resources,
                true,
            );
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(PDF_WORKER_POLL_INTERVAL),
            Err(_) => {
                reap_child(&mut child, true);
                return failed_execution(
                    "pdf_worker_wait_failed",
                    "PDF worker process status could not be read",
                    PdfWorkerDisposition::Crashed,
                    default_resources,
                    true,
                );
            }
        }
    };
    reap_child(&mut child, false);
    if !exit_status.success() {
        return failed_execution(
            "pdf_worker_crashed",
            "PDF worker exited during a native PDF operation",
            PdfWorkerDisposition::Crashed,
            default_resources,
            true,
        );
    }

    let report = match read_worker_report(&report_path) {
        Ok(report) => report,
        Err(failure) => {
            return IsolatedPdfExecution {
                result: Err(failure),
                disposition: PdfWorkerDisposition::ProtocolFailure,
                last_worker_resources: default_resources,
                child_started: true,
                child_reaped: true,
            };
        }
    };
    let resources = report.resources;
    if let Some(error) = report.error {
        return IsolatedPdfExecution {
            result: Err(PdfWorkerFailure {
                code: error.code,
                message: error.message,
            }),
            disposition: PdfWorkerDisposition::CleanExit,
            last_worker_resources: resources,
            child_started: true,
            child_reaped: true,
        };
    }
    let Some(metadata) = report.metadata else {
        return failed_execution(
            "pdf_worker_protocol_failed",
            "PDF worker response omitted document metadata",
            PdfWorkerDisposition::ProtocolFailure,
            resources,
            true,
        );
    };
    let pages = match read_worker_pages(temporary.path(), &report.pages) {
        Ok(pages) => pages,
        Err(failure) => {
            return IsolatedPdfExecution {
                result: Err(failure),
                disposition: PdfWorkerDisposition::ProtocolFailure,
                last_worker_resources: resources,
                child_started: true,
                child_reaped: true,
            };
        }
    };
    IsolatedPdfExecution {
        result: Ok(IsolatedPdfSuccess { metadata, pages }),
        disposition: PdfWorkerDisposition::CleanExit,
        last_worker_resources: resources,
        child_started: true,
        child_reaped: true,
    }
}

fn read_worker_report(path: &Path) -> Result<PdfWorkerFileReport, PdfWorkerFailure> {
    let bytes =
        read_regular_file_nofollow_bounded(path, MAX_PDF_WORKER_REPORT_BYTES).map_err(|_| {
            PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker response could not be read".into(),
            }
        })?;
    let report: PdfWorkerFileReport =
        serde_json::from_slice(&bytes).map_err(|_| PdfWorkerFailure {
            code: "pdf_worker_protocol_failed".into(),
            message: "PDF worker response was invalid".into(),
        })?;
    if report.schema_version != PDF_WORKER_SCHEMA_VERSION
        || !matches!(report.status.as_str(), "success" | "error")
    {
        return Err(PdfWorkerFailure {
            code: "pdf_worker_protocol_failed".into(),
            message: "PDF worker response schema was unsupported".into(),
        });
    }
    Ok(report)
}

fn read_worker_pages(
    directory: &Path,
    page_files: &[PdfWorkerPageFile],
) -> Result<Vec<PdfPageBitmap>, PdfWorkerFailure> {
    read_worker_pages_with_limits(
        directory,
        page_files,
        MAX_PDF_WORKER_PAGE_BYTES,
        MAX_PDF_WORKER_TOTAL_PAGE_BYTES,
    )
}

fn read_worker_pages_with_limits(
    directory: &Path,
    page_files: &[PdfWorkerPageFile],
    max_page_bytes: usize,
    max_total_bytes: usize,
) -> Result<Vec<PdfPageBitmap>, PdfWorkerFailure> {
    let mut validated = Vec::with_capacity(page_files.len());
    let mut cumulative_bytes = 0usize;
    for page in page_files {
        let file_path = Path::new(&page.file_name);
        if file_path.components().count() != 1
            || !matches!(file_path.components().next(), Some(Component::Normal(_)))
        {
            return Err(PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker returned an unsafe bitmap path".into(),
            });
        }
        let expected = (page.width as usize)
            .checked_mul(page.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap dimensions overflowed".into(),
            })?;
        if page.rgba_bytes != expected {
            return Err(PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap size was invalid".into(),
            });
        }
        if expected > max_page_bytes {
            return Err(PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap exceeded per-page byte budget".into(),
            });
        }
        cumulative_bytes = cumulative_bytes
            .checked_add(expected)
            .filter(|&total| total <= max_total_bytes)
            .ok_or_else(|| PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmaps exceeded cumulative byte budget".into(),
            })?;
        validated.push((page, file_path, expected));
    }

    let mut pages = Vec::with_capacity(validated.len());
    for (page, file_path, expected) in validated {
        let (file, meta) = open_regular_file_nofollow_nonblock(&directory.join(file_path))
            .map_err(|_| PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap could not be read".into(),
            })?;
        if meta.len() > expected as u64 {
            return Err(PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap size was invalid".into(),
            });
        }
        let initial_cap = meta.len().min(expected as u64).min(1024 * 1024) as usize;
        let mut rgba = Vec::with_capacity(initial_cap);
        file.take((expected as u64).saturating_add(1))
            .read_to_end(&mut rgba)
            .map_err(|_| PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap could not be read".into(),
            })?;
        if rgba.len() != expected {
            return Err(PdfWorkerFailure {
                code: "pdf_worker_protocol_failed".into(),
                message: "PDF worker bitmap size was invalid".into(),
            });
        }
        pages.push(PdfPageBitmap {
            page_index: page.page_index,
            width: page.width,
            height: page.height,
            rgba: rgba.into(),
        });
    }
    Ok(pages)
}

fn failed_execution(
    code: &str,
    message: &str,
    disposition: PdfWorkerDisposition,
    resources: ContentResourceMetrics,
    child_reaped: bool,
) -> IsolatedPdfExecution {
    IsolatedPdfExecution {
        result: Err(PdfWorkerFailure {
            code: code.into(),
            message: message.into(),
        }),
        disposition,
        last_worker_resources: resources,
        child_started: child_reaped,
        child_reaped,
    }
}

pub fn released_worker_resources() -> ContentResourceMetrics {
    ContentResourceMetrics {
        resident_items: 0,
        resident_bytes: 0,
        budget_items: PDF_WORKER_CACHE_PAGE_LIMIT,
        budget_bytes: PDF_WORKER_CACHE_BUDGET_BYTES,
        evictions: 0,
    }
}

fn reap_child(child: &mut Child, kill: bool) {
    if kill {
        let _ = child.kill();
    }
    let _ = child.wait();
}

#[allow(clippy::too_many_arguments)]
pub fn run_pdf_worker_once(
    library_path: impl AsRef<Path>,
    document_path: impl AsRef<Path>,
    generation: u64,
    page_index: usize,
    target_width: u16,
    output_directory: impl AsRef<Path>,
    report_path: impl AsRef<Path>,
    fault_mode: &str,
) -> Result<(), Box<dyn Error>> {
    let fault_mode =
        PdfWorkerFaultMode::parse(fault_mode).ok_or("invalid PDF worker fault mode")?;
    match fault_mode {
        PdfWorkerFaultMode::Crash => std::process::abort(),
        PdfWorkerFaultMode::Hang => thread::sleep(Duration::from_secs(60)),
        PdfWorkerFaultMode::None => {}
    }
    let output_directory = output_directory.as_ref();
    let report_path = report_path.as_ref();
    if !output_directory.as_os_str().is_empty() {
        fs::create_dir_all(output_directory)?;
    }
    let mut controller = PdfDocumentController::with_cache_budget(
        PDF_WORKER_CACHE_PAGE_LIMIT,
        PDF_WORKER_CACHE_BUDGET_BYTES,
    )?;
    let result = (|| -> VibexResult<(PdfDocumentMetadata, Vec<PdfPageBitmap>)> {
        controller.activate(generation)?;
        let bytes = read_pdf_source(document_path)?;
        let engine = PdfiumEngine::bind(library_path)?;
        let metadata = controller.open(&engine, bytes, None, generation)?.clone();
        let pages = controller.render_viewport(
            &engine,
            None,
            PdfViewportRequest {
                first_visible_page: page_index,
                last_visible_page: page_index,
                target_width,
            },
            &PdfCancellationToken::default(),
        )?;
        Ok((metadata, pages))
    })();
    let report = match result {
        Ok((metadata, pages)) => {
            let mut page_files = Vec::with_capacity(pages.len());
            for page in pages {
                let file_name = format!("page-{}-{}.rgba", page.page_index, target_width);
                write_bytes_atomic(&output_directory.join(&file_name), &page.rgba)?;
                page_files.push(PdfWorkerPageFile {
                    page_index: page.page_index,
                    width: page.width,
                    height: page.height,
                    rgba_bytes: page.rgba.len(),
                    file_name,
                });
            }
            PdfWorkerFileReport {
                schema_version: PDF_WORKER_SCHEMA_VERSION.into(),
                status: "success".into(),
                metadata: Some(metadata),
                pages: page_files,
                resources: controller.diagnostics().resources,
                error: None,
            }
        }
        Err(error) => PdfWorkerFileReport {
            schema_version: PDF_WORKER_SCHEMA_VERSION.into(),
            status: "error".into(),
            metadata: None,
            pages: Vec::new(),
            resources: controller.diagnostics().resources,
            error: Some(PdfWorkerFileError {
                code: error.code,
                message: error.message,
            }),
        },
    };
    write_bytes_atomic(report_path, &serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfWorkerSupervisorReport {
    schema_version: &'static str,
    status: &'static str,
    normal_render_passed: bool,
    crash_detected: bool,
    crash_error_code: String,
    timeout_detected: bool,
    timeout_error_code: String,
    recovery_after_crash_passed: bool,
    recovery_after_timeout_passed: bool,
    children_started: usize,
    children_reaped: usize,
    privacy: PdfWorkerSupervisorPrivacy,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PdfWorkerSupervisorPrivacy {
    document_path_stored: bool,
    page_content_stored: bool,
    raw_stderr_stored: bool,
}

pub fn run_pdf_worker_supervisor(
    library_path: impl AsRef<Path>,
    document_path: impl AsRef<Path>,
) -> Result<PdfWorkerSupervisorReport, Box<dyn Error>> {
    let library_path = library_path.as_ref();
    let document_path = document_path.as_ref();
    let normal = run_isolated_pdf_request(
        library_path,
        document_path,
        1,
        0,
        960,
        PDF_WORKER_TIMEOUT,
        &PdfCancellationToken::default(),
        PdfWorkerFaultMode::None,
    );
    let normal_render_passed = normal.disposition == PdfWorkerDisposition::CleanExit
        && normal
            .result
            .as_ref()
            .is_ok_and(|success| !success.pages.is_empty());
    let crash = run_isolated_pdf_request(
        library_path,
        document_path,
        2,
        0,
        960,
        Duration::from_secs(2),
        &PdfCancellationToken::default(),
        PdfWorkerFaultMode::Crash,
    );
    let crash_error_code = crash
        .result
        .as_ref()
        .err()
        .map_or(String::new(), |error| error.code.clone());
    let crash_detected = crash.disposition == PdfWorkerDisposition::Crashed
        && crash_error_code == "pdf_worker_crashed";
    let recovery_after_crash = run_isolated_pdf_request(
        library_path,
        document_path,
        3,
        0,
        960,
        PDF_WORKER_TIMEOUT,
        &PdfCancellationToken::default(),
        PdfWorkerFaultMode::None,
    );
    let recovery_after_crash_passed = recovery_after_crash.result.is_ok();
    let timeout = run_isolated_pdf_request(
        library_path,
        document_path,
        4,
        0,
        960,
        Duration::from_millis(250),
        &PdfCancellationToken::default(),
        PdfWorkerFaultMode::Hang,
    );
    let timeout_error_code = timeout
        .result
        .as_ref()
        .err()
        .map_or(String::new(), |error| error.code.clone());
    let timeout_detected = timeout.disposition == PdfWorkerDisposition::TimedOut
        && timeout_error_code == "pdf_worker_timeout";
    let recovery_after_timeout = run_isolated_pdf_request(
        library_path,
        document_path,
        5,
        0,
        960,
        PDF_WORKER_TIMEOUT,
        &PdfCancellationToken::default(),
        PdfWorkerFaultMode::None,
    );
    let recovery_after_timeout_passed = recovery_after_timeout.result.is_ok();
    let executions = [
        &normal,
        &crash,
        &recovery_after_crash,
        &timeout,
        &recovery_after_timeout,
    ];
    let children_started = executions
        .iter()
        .filter(|execution| execution.child_started)
        .count();
    let children_reaped = executions
        .iter()
        .filter(|execution| execution.child_reaped)
        .count();
    if !normal_render_passed
        || !crash_detected
        || !timeout_detected
        || !recovery_after_crash_passed
        || !recovery_after_timeout_passed
        || children_started != executions.len()
        || children_reaped != executions.len()
    {
        return Err("PDF worker supervisor contract failed".into());
    }
    Ok(PdfWorkerSupervisorReport {
        schema_version: "pdf-worker-supervisor-run.v1",
        status: "passed",
        normal_render_passed,
        crash_detected,
        crash_error_code,
        timeout_detected,
        timeout_error_code,
        recovery_after_crash_passed,
        recovery_after_timeout_passed,
        children_started,
        children_reaped,
        privacy: PdfWorkerSupervisorPrivacy {
            document_path_stored: false,
            page_content_stored: false,
            raw_stderr_stored: false,
        },
    })
}

const PDF_WORKER_SOAK_ITERATIONS: usize = 49;
const PDF_WORKER_SOAK_EXPECTED_NORMAL: usize = 37;
const PDF_WORKER_SOAK_EXPECTED_FAULTS_PER_KIND: usize = 4;
const PDF_WORKER_SOAK_EXPECTED_RECOVERIES: usize = 12;
const PDF_WORKER_SOAK_RSS_GROWTH_BUDGET_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfWorkerSoakReport {
    schema_version: &'static str,
    status: &'static str,
    iterations: usize,
    normal_requests: usize,
    cancellations: usize,
    crashes: usize,
    timeouts: usize,
    recoveries_passed: usize,
    unexpected_failures: usize,
    children_started: usize,
    children_reaped: usize,
    initial_parent_rss_bytes: usize,
    final_parent_rss_bytes: usize,
    peak_parent_rss_bytes: usize,
    parent_rss_growth_bytes: usize,
    rss_growth_budget_bytes: usize,
    initial_open_fds: usize,
    final_open_fds: usize,
    initial_direct_children: usize,
    final_direct_children: usize,
    initial_worker_temp_directories: usize,
    final_worker_temp_directories: usize,
    longest_request_ms: u128,
    current_resources: ContentResourceMetrics,
    last_worker_resources: ContentResourceMetrics,
    privacy: PdfWorkerSoakPrivacy,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PdfWorkerSoakPrivacy {
    document_path_stored: bool,
    page_content_stored: bool,
    raw_stderr_stored: bool,
    temporary_path_stored: bool,
}

pub fn run_pdf_worker_soak(
    library_path: impl AsRef<Path>,
    document_path: impl AsRef<Path>,
) -> Result<PdfWorkerSoakReport, Box<dyn Error>> {
    let library_path = library_path.as_ref();
    let document_path = document_path.as_ref();
    let initial_parent_rss_bytes = process_rss_bytes().ok_or("process RSS is unavailable")?;
    let initial_open_fds = open_fd_count().ok_or("process FD count is unavailable")?;
    let initial_direct_children = direct_child_count().ok_or("child count is unavailable")?;
    let initial_worker_temp_directories =
        worker_temp_directory_count().ok_or("worker temporary directory count is unavailable")?;

    let mut normal_requests = 0usize;
    let mut cancellations = 0usize;
    let mut crashes = 0usize;
    let mut timeouts = 0usize;
    let mut recoveries_passed = 0usize;
    let mut unexpected_failures = 0usize;
    let mut children_started = 0usize;
    let mut children_reaped = 0usize;
    let mut peak_parent_rss_bytes = initial_parent_rss_bytes;
    let mut longest_request_ms = 0u128;
    let mut last_worker_resources = released_worker_resources();
    let mut recovery_pending = false;

    for iteration in 0..PDF_WORKER_SOAK_ITERATIONS {
        let position = iteration % 12;
        let fault_mode = match position {
            9 => PdfWorkerFaultMode::Crash,
            11 => PdfWorkerFaultMode::Hang,
            _ => PdfWorkerFaultMode::None,
        };
        let cancellation = PdfCancellationToken::default();
        if position == 7 {
            cancellation.cancel();
        }
        let timeout = if fault_mode == PdfWorkerFaultMode::Hang {
            Duration::from_millis(250)
        } else {
            PDF_WORKER_TIMEOUT
        };
        let started = Instant::now();
        let execution = run_isolated_pdf_request(
            library_path,
            document_path,
            iteration as u64 + 1,
            iteration % 12,
            960,
            timeout,
            &cancellation,
            fault_mode,
        );
        longest_request_ms = longest_request_ms.max(started.elapsed().as_millis());
        children_started += usize::from(execution.child_started);
        children_reaped += usize::from(execution.child_reaped);
        last_worker_resources = execution.last_worker_resources;

        let expected = if position == 7 {
            cancellations += 1;
            execution.disposition == PdfWorkerDisposition::Cancelled
                && execution
                    .result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.code == "pdf_render_cancelled")
        } else if fault_mode == PdfWorkerFaultMode::Crash {
            crashes += 1;
            execution.disposition == PdfWorkerDisposition::Crashed
                && execution
                    .result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.code == "pdf_worker_crashed")
        } else if fault_mode == PdfWorkerFaultMode::Hang {
            timeouts += 1;
            execution.disposition == PdfWorkerDisposition::TimedOut
                && execution
                    .result
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.code == "pdf_worker_timeout")
        } else {
            normal_requests += 1;
            let succeeded = execution.disposition == PdfWorkerDisposition::CleanExit
                && execution
                    .result
                    .as_ref()
                    .is_ok_and(|success| !success.pages.is_empty());
            if succeeded && recovery_pending {
                recoveries_passed += 1;
                recovery_pending = false;
            }
            succeeded
        };
        if !expected {
            unexpected_failures += 1;
        }
        if position == 7
            || fault_mode == PdfWorkerFaultMode::Crash
            || fault_mode == PdfWorkerFaultMode::Hang
        {
            recovery_pending = true;
        }
        peak_parent_rss_bytes = peak_parent_rss_bytes
            .max(process_rss_bytes().ok_or("process RSS disappeared during soak")?);
    }

    let final_parent_rss_bytes = process_rss_bytes().ok_or("process RSS is unavailable")?;
    let final_open_fds = open_fd_count().ok_or("process FD count is unavailable")?;
    let final_direct_children = direct_child_count().ok_or("child count is unavailable")?;
    let final_worker_temp_directories =
        worker_temp_directory_count().ok_or("worker temporary directory count is unavailable")?;
    let parent_rss_growth_bytes = final_parent_rss_bytes.saturating_sub(initial_parent_rss_bytes);
    let passed = normal_requests == PDF_WORKER_SOAK_EXPECTED_NORMAL
        && cancellations == PDF_WORKER_SOAK_EXPECTED_FAULTS_PER_KIND
        && crashes == PDF_WORKER_SOAK_EXPECTED_FAULTS_PER_KIND
        && timeouts == PDF_WORKER_SOAK_EXPECTED_FAULTS_PER_KIND
        && recoveries_passed == PDF_WORKER_SOAK_EXPECTED_RECOVERIES
        && unexpected_failures == 0
        && children_started == PDF_WORKER_SOAK_ITERATIONS
        && children_reaped == PDF_WORKER_SOAK_ITERATIONS
        && parent_rss_growth_bytes <= PDF_WORKER_SOAK_RSS_GROWTH_BUDGET_BYTES
        && final_open_fds <= initial_open_fds.saturating_add(1)
        && final_direct_children == initial_direct_children
        && final_worker_temp_directories == initial_worker_temp_directories
        && released_worker_resources().resident_items == 0
        && released_worker_resources().resident_bytes == 0
        && last_worker_resources.is_within_budget();

    Ok(PdfWorkerSoakReport {
        schema_version: "pdf-worker-soak-run.v1",
        status: if passed { "passed" } else { "failed" },
        iterations: PDF_WORKER_SOAK_ITERATIONS,
        normal_requests,
        cancellations,
        crashes,
        timeouts,
        recoveries_passed,
        unexpected_failures,
        children_started,
        children_reaped,
        initial_parent_rss_bytes,
        final_parent_rss_bytes,
        peak_parent_rss_bytes,
        parent_rss_growth_bytes,
        rss_growth_budget_bytes: PDF_WORKER_SOAK_RSS_GROWTH_BUDGET_BYTES,
        initial_open_fds,
        final_open_fds,
        initial_direct_children,
        final_direct_children,
        initial_worker_temp_directories,
        final_worker_temp_directories,
        longest_request_ms,
        current_resources: released_worker_resources(),
        last_worker_resources,
        privacy: PdfWorkerSoakPrivacy {
            document_path_stored: false,
            page_content_stored: false,
            raw_stderr_stored: false,
            temporary_path_stored: false,
        },
    })
}

#[cfg(target_os = "linux")]
fn process_rss_bytes() -> Option<usize> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let kib = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse::<usize>()
        .ok()?;
    kib.checked_mul(1024)
}

#[cfg(not(target_os = "linux"))]
fn process_rss_bytes() -> Option<usize> {
    None
}

#[cfg(target_os = "linux")]
fn open_fd_count() -> Option<usize> {
    Some(fs::read_dir("/proc/self/fd").ok()?.count())
}

#[cfg(not(target_os = "linux"))]
fn open_fd_count() -> Option<usize> {
    None
}

#[cfg(target_os = "linux")]
fn direct_child_count() -> Option<usize> {
    let path = format!(
        "/proc/{}/task/{}/children",
        std::process::id(),
        std::process::id()
    );
    let children = fs::read_to_string(path).ok()?;
    Some(children.split_whitespace().count())
}

#[cfg(not(target_os = "linux"))]
fn direct_child_count() -> Option<usize> {
    None
}

fn worker_temp_directory_count() -> Option<usize> {
    let prefix = format!("vibex-pdf-worker-{}-", std::process::id());
    Some(
        fs::read_dir(pdf_worker_temp_base_dir())
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn released_worker_metrics_preserve_the_controller_budget() {
        let resources = released_worker_resources();
        assert_eq!(resources.resident_items, 0);
        assert_eq!(resources.resident_bytes, 0);
        assert_eq!(resources.budget_items, PDF_WORKER_CACHE_PAGE_LIMIT);
        assert_eq!(resources.budget_bytes, PDF_WORKER_CACHE_BUDGET_BYTES);
    }

    #[test]
    fn worker_bitmap_protocol_rejects_nested_paths_and_overflow() {
        let temporary = PdfWorkerTempDir::create().unwrap();
        let nested = PdfWorkerPageFile {
            page_index: 0,
            width: 1,
            height: 1,
            rgba_bytes: 4,
            file_name: "nested/page.rgba".into(),
        };
        assert_eq!(
            read_worker_pages(temporary.path(), &[nested])
                .unwrap_err()
                .code,
            "pdf_worker_protocol_failed"
        );

        let overflow = PdfWorkerPageFile {
            page_index: 0,
            width: u32::MAX,
            height: u32::MAX,
            rgba_bytes: usize::MAX,
            file_name: "page.rgba".into(),
        };
        assert_eq!(
            read_worker_pages(temporary.path(), &[overflow])
                .unwrap_err()
                .code,
            "pdf_worker_protocol_failed"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_soak_process_metrics_are_available() {
        assert!(process_rss_bytes().is_some_and(|bytes| bytes > 0));
        assert!(open_fd_count().is_some_and(|count| count > 0));
        assert!(direct_child_count().is_some());
        assert!(worker_temp_directory_count().is_some());
    }

    #[test]
    fn pdf_worker_spawn_applies_windows_no_window_and_linux_pdeathsig() {
        let source = include_str!("pdf_worker.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("pdf_worker.rs test module boundary");
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("spawn_std_command_with_parent_death_signal"));
        assert!(!production.contains("command.spawn()"));
        assert!(!production.contains("fs::write("));
    }

    fn worker_tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn pdf_worker_atomic_write_enforces_0600_overwrites_and_cleans_up() {
        let dir = tempfile::tempdir().expect("tempdir");
        let page_path = dir.path().join("pages").join("page-0-960.rgba");
        let report_path = dir.path().join("reports").join("report.json");

        write_bytes_atomic(&page_path, &[1, 2, 3, 4]).expect("write page");
        write_bytes_atomic(&report_path, br#"{"status":"initial"}"#).expect("write report");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&page_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&report_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        write_bytes_atomic(&page_path, &[5, 6, 7, 8]).expect("overwrite page");
        write_bytes_atomic(&report_path, br#"{"status":"success"}"#).expect("overwrite report");
        assert_eq!(fs::read(&page_path).expect("read page"), vec![5, 6, 7, 8]);
        assert_eq!(
            fs::read(&report_path).expect("read report"),
            br#"{"status":"success"}"#
        );
        assert!(worker_tmp_entries(page_path.parent().unwrap()).is_empty());
        assert!(worker_tmp_entries(report_path.parent().unwrap()).is_empty());

        let blocking_dir = dir.path().join("blocked.rgba");
        fs::create_dir(&blocking_dir).expect("create blocking dir");
        assert!(write_bytes_atomic(&blocking_dir, &[9, 9, 9, 9]).is_err());
        assert!(worker_tmp_entries(dir.path()).is_empty());
        assert!(write_bytes_atomic(Path::new(""), &[1]).is_err());
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by pdf_worker bare-relative test"]
    fn pdf_worker_bare_relative_helper() {
        if std::env::var_os("VIBEX_PDF_WORKER_BARE_RELATIVE").is_none() {
            return;
        }
        let report = Path::new("report.json");
        let page = Path::new("page-0-960.rgba");
        assert_eq!(report.parent(), Some(Path::new("")));
        write_bytes_atomic(page, &[10, 20, 30, 40]).expect("bare relative page");
        write_bytes_atomic(report, br#"{"status":"success"}"#).expect("bare relative report");
    }

    #[test]
    fn pdf_worker_atomic_write_supports_bare_relative_filenames() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "pdf_worker::tests::pdf_worker_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_PDF_WORKER_BARE_RELATIVE", "1")
            .output()
            .expect("run pdf_worker bare-relative helper");
        assert!(
            output.status.success(),
            "pdf_worker bare-relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let page = dir.path().join("page-0-960.rgba");
        let report = dir.path().join("report.json");
        assert_eq!(fs::read(&page).expect("read page"), vec![10, 20, 30, 40]);
        assert_eq!(
            fs::read(&report).expect("read report"),
            br#"{"status":"success"}"#
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&page).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&report).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(worker_tmp_entries(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn pdf_worker_atomic_write_skips_and_rejects_symlink_temp_collisions() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("page-0-960.rgba");
        let victim = dir.path().join("victim.rgba");
        let pid = std::process::id();

        let seq = AtomicU64::new(0);
        symlink(
            &victim,
            dir.path().join(format!(".page-0-960.rgba.tmp.{pid}.0")),
        )
        .expect("create colliding symlink");
        write_bytes_atomic_with_seq(&target, &[1, 2, 3, 4], &seq)
            .expect("should skip symlink slot 0");
        assert!(
            !victim.exists(),
            "dangling temp symlink must not be followed"
        );
        assert_eq!(fs::read(&target).expect("read target"), vec![1, 2, 3, 4]);
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let exhausted_dir = dir.path().join("exhausted");
        fs::create_dir(&exhausted_dir).expect("mkdir exhausted");
        let victim_exhausted = dir.path().join("victim-exhausted.rgba");
        for slot in 0..MAX_PDF_WORKER_TEMP_ATTEMPTS {
            symlink(
                &victim_exhausted,
                exhausted_dir.join(format!(".report.json.tmp.{pid}.{slot}")),
            )
            .expect("seed symlink collision");
        }
        let seq_exhausted = AtomicU64::new(0);
        let err =
            write_bytes_atomic_with_seq(&exhausted_dir.join("report.json"), b"{}", &seq_exhausted)
                .expect_err("exhausted symlink collisions must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!victim_exhausted.exists());
    }

    #[test]
    fn pdf_worker_temp_dir_prefers_tmpdir_home_tmp_and_enforces_0700() {
        use std::ffi::OsString;

        let dir = tempfile::tempdir().expect("tempdir");
        let fake_home = dir.path().join("home");
        fs::create_dir_all(&fake_home).unwrap();
        let fallback = dir.path().join("fallback");
        let explicit_tmpdir = dir.path().join("custom-tmpdir");

        assert_eq!(
            pdf_worker_temp_base_dir_from(
                Some(explicit_tmpdir.as_os_str().to_os_string()),
                Some(fake_home.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            explicit_tmpdir
        );
        // Empty TMPDIR falls back to $HOME/tmp and creates it if missing.
        let home_tmp = pdf_worker_temp_base_dir_from(
            Some(OsString::from("   ")),
            Some(fake_home.as_os_str().to_os_string()),
            fallback.clone(),
        );
        assert_eq!(home_tmp, fake_home.join("tmp"));
        assert!(home_tmp.is_dir());

        // Neither TMPDIR nor HOME falls back to std::env::temp_dir() argument.
        assert_eq!(
            pdf_worker_temp_base_dir_from(None, None, fallback.clone()),
            fallback
        );

        let worker_dir = PdfWorkerTempDir::create_in(&home_tmp).expect("create worker temp dir");
        let created_path = worker_dir.path().to_path_buf();
        assert!(created_path.is_dir());
        assert!(created_path.starts_with(&home_tmp));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&created_path).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        drop(worker_dir);
        assert!(!created_path.exists());
    }

    #[test]
    fn read_worker_report_enforces_size_cap_and_rejects_non_regular_files() {
        let dir = tempfile::tempdir().expect("tempdir");

        let valid_report = PdfWorkerFileReport {
            schema_version: PDF_WORKER_SCHEMA_VERSION.into(),
            status: "success".into(),
            metadata: None,
            pages: Vec::new(),
            resources: released_worker_resources(),
            error: None,
        };
        let valid_path = dir.path().join("report.json");
        write_bytes_atomic(
            &valid_path,
            &serde_json::to_vec(&valid_report).expect("encode report"),
        )
        .expect("write report");
        let parsed = read_worker_report(&valid_path).expect("valid report should parse");
        assert_eq!(parsed.status, "success");

        // Oversized report (> 4 MiB) must be rejected before JSON parsing.
        let oversized = dir.path().join("oversized.json");
        let file = fs::File::create(&oversized).expect("create oversized");
        file.set_len((MAX_PDF_WORKER_REPORT_BYTES as u64) + 1)
            .expect("set_len oversized");
        assert_eq!(
            read_worker_report(&oversized).unwrap_err().code,
            "pdf_worker_protocol_failed"
        );

        // Directory must be rejected.
        let report_dir = dir.path().join("report-dir");
        fs::create_dir(&report_dir).expect("mkdir");
        assert_eq!(
            read_worker_report(&report_dir).unwrap_err().code,
            "pdf_worker_protocol_failed"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let report_link = dir.path().join("report-link.json");
            symlink(&valid_path, &report_link).expect("symlink report");
            assert_eq!(
                read_worker_report(&report_link).unwrap_err().code,
                "pdf_worker_protocol_failed"
            );

            let fifo_path = dir.path().join("report.fifo");
            let status = Command::new("mkfifo")
                .arg(&fifo_path)
                .status()
                .expect("run mkfifo");
            assert!(status.success(), "mkfifo should succeed");
            assert_eq!(
                read_worker_report(&fifo_path).unwrap_err().code,
                "pdf_worker_protocol_failed"
            );
        }
    }

    #[test]
    fn read_worker_pages_validates_budgets_before_reading_and_rejects_unsafe_files() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Valid 1x1 RGBA page succeeds.
        let valid_name = "page-0.rgba";
        write_bytes_atomic(&dir.path().join(valid_name), &[1, 2, 3, 4]).expect("write page");
        let loaded = read_worker_pages(
            dir.path(),
            &[PdfWorkerPageFile {
                page_index: 0,
                width: 1,
                height: 1,
                rgba_bytes: 4,
                file_name: valid_name.into(),
            }],
        )
        .expect("valid page should load");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].rgba.as_ref(), &[1, 2, 3, 4]);

        // Mismatched rgba_bytes vs width*height*4 is rejected before reading even when file is absent.
        let mismatch = PdfWorkerPageFile {
            page_index: 0,
            width: 2,
            height: 2,
            rgba_bytes: 4,
            file_name: "missing.rgba".into(),
        };
        let err = read_worker_pages(dir.path(), &[mismatch]).unwrap_err();
        assert_eq!(err.code, "pdf_worker_protocol_failed");
        assert!(err.message.contains("size was invalid"));

        // Per-page budget (> 128 MiB) rejected BEFORE reading (file does not even exist).
        let huge_page = PdfWorkerPageFile {
            page_index: 0,
            width: 8_192,
            height: 8_192,
            rgba_bytes: 8_192 * 8_192 * 4,
            file_name: "absent-huge.rgba".into(),
        };
        let err = read_worker_pages(dir.path(), &[huge_page]).unwrap_err();
        assert_eq!(err.code, "pdf_worker_protocol_failed");
        assert!(err.message.contains("per-page"));

        // Cumulative budget (> 512 MiB) rejected BEFORE reading any file.
        let five_big_pages: Vec<PdfWorkerPageFile> = (0..5)
            .map(|idx| PdfWorkerPageFile {
                page_index: idx,
                width: 5_600,
                height: 5_600,
                rgba_bytes: 5_600 * 5_600 * 4,
                file_name: format!("absent-{idx}.rgba"),
            })
            .collect();
        let err = read_worker_pages(dir.path(), &five_big_pages).unwrap_err();
        assert_eq!(err.code, "pdf_worker_protocol_failed");
        assert!(err.message.contains("cumulative"));

        // On-disk file larger than expected is rejected without slurping.
        write_bytes_atomic(&dir.path().join("too-big.rgba"), &[0u8; 32]).expect("write too-big");
        let err = read_worker_pages(
            dir.path(),
            &[PdfWorkerPageFile {
                page_index: 0,
                width: 1,
                height: 1,
                rgba_bytes: 4,
                file_name: "too-big.rgba".into(),
            }],
        )
        .unwrap_err();
        assert_eq!(err.code, "pdf_worker_protocol_failed");

        // On-disk file shorter than expected is rejected.
        write_bytes_atomic(&dir.path().join("too-small.rgba"), &[0u8; 2]).expect("write too-small");
        let err = read_worker_pages(
            dir.path(),
            &[PdfWorkerPageFile {
                page_index: 0,
                width: 1,
                height: 1,
                rgba_bytes: 4,
                file_name: "too-small.rgba".into(),
            }],
        )
        .unwrap_err();
        assert_eq!(err.code, "pdf_worker_protocol_failed");

        // Directory named as a page bitmap is rejected.
        fs::create_dir(dir.path().join("dir.rgba")).expect("mkdir");
        let err = read_worker_pages(
            dir.path(),
            &[PdfWorkerPageFile {
                page_index: 0,
                width: 1,
                height: 1,
                rgba_bytes: 4,
                file_name: "dir.rgba".into(),
            }],
        )
        .unwrap_err();
        assert_eq!(err.code, "pdf_worker_protocol_failed");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            symlink(
                dir.path().join(valid_name),
                dir.path().join("link-page.rgba"),
            )
            .expect("symlink page");
            let err = read_worker_pages(
                dir.path(),
                &[PdfWorkerPageFile {
                    page_index: 0,
                    width: 1,
                    height: 1,
                    rgba_bytes: 4,
                    file_name: "link-page.rgba".into(),
                }],
            )
            .unwrap_err();
            assert_eq!(err.code, "pdf_worker_protocol_failed");

            let fifo_path = dir.path().join("fifo-page.rgba");
            let status = Command::new("mkfifo")
                .arg(&fifo_path)
                .status()
                .expect("run mkfifo");
            assert!(status.success(), "mkfifo should succeed");
            let err = read_worker_pages(
                dir.path(),
                &[PdfWorkerPageFile {
                    page_index: 0,
                    width: 1,
                    height: 1,
                    rgba_bytes: 4,
                    file_name: "fifo-page.rgba".into(),
                }],
            )
            .unwrap_err();
            assert_eq!(err.code, "pdf_worker_protocol_failed");
        }
    }
}
