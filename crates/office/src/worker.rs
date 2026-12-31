use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use vibex_core::{
    OFFICE_MAX_COMPACT_SOURCE_BYTES, OFFICE_MAX_METAFILE_SVG_BYTES, OFFICE_MAX_OOXML_SOURCE_BYTES,
    OFFICE_WORKER_TIMEOUT_MS, OfficeDocumentSnapshot, OfficeFontSubstitution, OfficeGitDiffSummary,
    OfficeHitBox, OfficeMetafileKind, OfficeMetafilePayload, OfficeRenderTarget,
    OfficeRenderedImage, VibexError, VibexResult, office_codes,
};

use crate::diff::diff_office_revisions;
use crate::limits::read_office_source_file;
use crate::metafile::convert_metafile_to_svg;
use crate::session::OfficeDocumentSession;

pub const OFFICE_WORKER_CLI_FLAG: &str = "--native-content-office-worker";
pub const OFFICE_WORKER_TIMEOUT: Duration = Duration::from_millis(OFFICE_WORKER_TIMEOUT_MS);

const OFFICE_WORKER_SCHEMA_VERSION: &str = "office-worker-once.v1";
const OFFICE_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_WORKER_TEMP_ATTEMPTS: usize = 64;
const MAX_WORKER_REPORT_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKER_ARTIFACT_BYTES: usize = 128 * 1024 * 1024;

static WORKER_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);
static WORKER_ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default)]
pub struct OfficeCancellationToken(Arc<AtomicBool>);

impl OfficeCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeWorkerFaultMode {
    None,
    Crash,
    Hang,
}

impl OfficeWorkerFaultMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Crash => "crash",
            Self::Hang => "hang",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::None),
            "crash" => Some(Self::Crash),
            "hang" => Some(Self::Hang),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeWorkerDisposition {
    CleanExit,
    Cancelled,
    TimedOut,
    Crashed,
    ProtocolFailure,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OfficeWorkerJob {
    PreflightAndOpen {
        document_path: PathBuf,
        instantiate_template_as_new: bool,
    },
    RenderPage {
        document_path: PathBuf,
        target: OfficeRenderTarget,
        scale: f32,
    },
    ExportPdf {
        document_path: PathBuf,
    },
    ConvertMetafile {
        document_path: PathBuf,
    },
    DiffRevisions {
        base_path: PathBuf,
        revised_path: PathBuf,
    },
}

#[derive(Debug, Clone)]
pub enum OfficeWorkerOutput {
    Opened {
        snapshot: Box<OfficeDocumentSnapshot>,
        metafile: Option<OfficeMetafilePayload>,
    },
    Rendered(Box<OfficeRenderedImage>),
    ExportedPdf {
        pdf_bytes: Vec<u8>,
        warnings: Vec<String>,
    },
    ConvertedMetafile(OfficeMetafilePayload),
    DiffSummary(Box<OfficeGitDiffSummary>),
}

#[derive(Debug)]
pub struct IsolatedOfficeExecution {
    pub result: VibexResult<OfficeWorkerOutput>,
    pub disposition: OfficeWorkerDisposition,
    pub duration_ms: u64,
    pub child_started: bool,
    pub child_reaped: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "payloadKind", content = "data", rename_all = "snake_case")]
enum WorkerReportPayload {
    Opened {
        snapshot: Box<OfficeDocumentSnapshot>,
        metafile_info: Option<WorkerMetafileInfo>,
    },
    Rendered {
        target_key: String,
        width_px: u32,
        height_px: u32,
        page_width_pt: f32,
        page_height_pt: f32,
        artifact_name: String,
        interactive_boxes: Vec<OfficeHitBox>,
        font_substitutions: Vec<OfficeFontSubstitution>,
    },
    ExportedPdf {
        artifact_name: String,
        warnings: Vec<String>,
    },
    ConvertedMetafile(WorkerMetafileInfo),
    DiffSummary(Box<OfficeGitDiffSummary>),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerMetafileInfo {
    kind: OfficeMetafileKind,
    width_px: u32,
    height_px: u32,
    omitted_records: u64,
    artifact_name: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerFileReport {
    schema_version: String,
    payload: Option<WorkerReportPayload>,
    error: Option<VibexError>,
}

/// Checks `std::env::args_os()` for `--native-content-office-worker` and runs
/// the isolated child entrypoint if matched, returning `Some(exit_code)`.
pub fn try_run_office_worker_from_env_args() -> Option<i32> {
    let mut args = std::env::args_os();
    let _program = args.next()?;
    let first = args.next()?;
    if first.to_str()? != OFFICE_WORKER_CLI_FLAG {
        return None;
    }
    let collected: Vec<std::ffi::OsString> = args.collect();
    Some(run_office_worker_cli(&collected))
}

/// Executes a single supervised worker job given `[request_json_path, output_dir, report_path, fault_mode]`.
pub fn run_office_worker_cli(args: &[std::ffi::OsString]) -> i32 {
    if args.len() != 4 {
        return 2;
    }
    let request_path = PathBuf::from(&args[0]);
    let output_dir = PathBuf::from(&args[1]);
    let report_path = PathBuf::from(&args[2]);
    let Some(fault_mode) = args[3].to_str().and_then(OfficeWorkerFaultMode::parse) else {
        return 2;
    };

    match fault_mode {
        OfficeWorkerFaultMode::None => {}
        OfficeWorkerFaultMode::Crash => return 101,
        OfficeWorkerFaultMode::Hang => loop {
            thread::sleep(Duration::from_secs(60));
        },
    }

    let outcome = execute_worker_request(&request_path, &output_dir);
    let report = match outcome {
        Ok(payload) => WorkerFileReport {
            schema_version: OFFICE_WORKER_SCHEMA_VERSION.to_owned(),
            payload: Some(payload),
            error: None,
        },
        Err(mut error) => {
            // Strip any correlation or non-redacted fields; path/content never enter error.rs.
            error.path_safe_redaction_check();
            WorkerFileReport {
                schema_version: OFFICE_WORKER_SCHEMA_VERSION.to_owned(),
                payload: None,
                error: Some(error),
            }
        }
    };

    let Ok(encoded) = serde_json::to_vec(&report) else {
        return 3;
    };
    if write_bytes_atomic(&report_path, &encoded).is_err() {
        return 4;
    }
    0
}

/// Runs `job` inside a supervised child process with a hard deadline,
/// cancellation kill-and-reap, `0700` private temporary directory under `~/tmp`
/// (when `TMPDIR` or `HOME` is configured), and `O_NOFOLLOW | O_NONBLOCK`
/// output artifact verification.
pub fn run_isolated_office_job(
    job: &OfficeWorkerJob,
    timeout: Duration,
    cancellation: &OfficeCancellationToken,
    fault_mode: OfficeWorkerFaultMode,
    worker_executable_override: Option<&Path>,
) -> IsolatedOfficeExecution {
    let started = Instant::now();
    if cancellation.is_cancelled() {
        return IsolatedOfficeExecution {
            result: Err(VibexError::conflict(
                office_codes::CANCELLED,
                "Office operation was cancelled before worker startup",
            )),
            disposition: OfficeWorkerDisposition::Cancelled,
            duration_ms: 0,
            child_started: false,
            child_reaped: false,
        };
    }

    let temp_dir = match OfficeWorkerTempDir::create() {
        Ok(dir) => dir,
        Err(_) => {
            return IsolatedOfficeExecution {
                result: Err(VibexError::process(
                    office_codes::WORKER_PROTOCOL_FAILED,
                    "Office worker private temporary directory could not be created",
                )),
                disposition: OfficeWorkerDisposition::ProtocolFailure,
                duration_ms: started.elapsed().as_millis() as u64,
                child_started: false,
                child_reaped: false,
            };
        }
    };

    let request_path = temp_dir.path().join("request.json");
    let report_path = temp_dir.path().join("report.json");
    let Ok(request_bytes) = serde_json::to_vec(job) else {
        return IsolatedOfficeExecution {
            result: Err(VibexError::process(
                office_codes::WORKER_PROTOCOL_FAILED,
                "Office worker request could not be serialized",
            )),
            disposition: OfficeWorkerDisposition::ProtocolFailure,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: false,
            child_reaped: false,
        };
    };

    if write_bytes_atomic(&request_path, &request_bytes).is_err() {
        return IsolatedOfficeExecution {
            result: Err(VibexError::process(
                office_codes::WORKER_PROTOCOL_FAILED,
                "Office worker request file could not be written",
            )),
            disposition: OfficeWorkerDisposition::ProtocolFailure,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: false,
            child_reaped: false,
        };
    }

    let Some(executable) = resolve_worker_executable(worker_executable_override) else {
        return IsolatedOfficeExecution {
            result: Err(VibexError::process(
                office_codes::WORKER_PROTOCOL_FAILED,
                "Office worker executable could not be resolved",
            )),
            disposition: OfficeWorkerDisposition::ProtocolFailure,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: false,
            child_reaped: false,
        };
    };

    let mut command = Command::new(executable);
    command
        .arg(OFFICE_WORKER_CLI_FLAG)
        .arg(&request_path)
        .arg(temp_dir.path())
        .arg(&report_path)
        .arg(fault_mode.as_str())
        .env("TMPDIR", office_worker_temp_base_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    vibex_core::process_environment::apply_windows_no_window(&mut command);

    let mut child =
        match vibex_core::process_environment::spawn_std_command_with_parent_death_signal(command) {
            Ok(child) => child,
            Err(_) => {
                return IsolatedOfficeExecution {
                    result: Err(VibexError::process(
                        office_codes::WORKER_CRASHED,
                        "Office worker child process could not be spawned",
                    )),
                    disposition: OfficeWorkerDisposition::Crashed,
                    duration_ms: started.elapsed().as_millis() as u64,
                    child_started: false,
                    child_reaped: false,
                };
            }
        };

    let exit_status = loop {
        if cancellation.is_cancelled() {
            reap_child(&mut child, true);
            return IsolatedOfficeExecution {
                result: Err(VibexError::conflict(
                    office_codes::CANCELLED,
                    "Office worker operation was cancelled",
                )),
                disposition: OfficeWorkerDisposition::Cancelled,
                duration_ms: started.elapsed().as_millis() as u64,
                child_started: true,
                child_reaped: true,
            };
        }
        if started.elapsed() >= timeout {
            reap_child(&mut child, true);
            return IsolatedOfficeExecution {
                result: Err(VibexError::process(
                    office_codes::WORKER_TIMEOUT,
                    "Office worker exceeded the hard execution deadline",
                )),
                disposition: OfficeWorkerDisposition::TimedOut,
                duration_ms: started.elapsed().as_millis() as u64,
                child_started: true,
                child_reaped: true,
            };
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(OFFICE_WORKER_POLL_INTERVAL),
            Err(_) => {
                reap_child(&mut child, true);
                return IsolatedOfficeExecution {
                    result: Err(VibexError::process(
                        office_codes::WORKER_CRASHED,
                        "Office worker child status could not be polled",
                    )),
                    disposition: OfficeWorkerDisposition::Crashed,
                    duration_ms: started.elapsed().as_millis() as u64,
                    child_started: true,
                    child_reaped: true,
                };
            }
        }
    };

    reap_child(&mut child, false);
    if !exit_status.success() {
        return IsolatedOfficeExecution {
            result: Err(VibexError::process(
                office_codes::WORKER_CRASHED,
                "Office worker process terminated abnormally",
            )),
            disposition: OfficeWorkerDisposition::Crashed,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: true,
            child_reaped: true,
        };
    }

    let report_bytes =
        match read_regular_file_nofollow_bounded(&report_path, MAX_WORKER_REPORT_BYTES) {
            Ok(bytes) => bytes,
            Err(_) => {
                return IsolatedOfficeExecution {
                    result: Err(VibexError::process(
                        office_codes::WORKER_PROTOCOL_FAILED,
                        "Office worker exited without producing a valid report file",
                    )),
                    disposition: OfficeWorkerDisposition::ProtocolFailure,
                    duration_ms: started.elapsed().as_millis() as u64,
                    child_started: true,
                    child_reaped: true,
                };
            }
        };

    let report: WorkerFileReport = match serde_json::from_slice::<WorkerFileReport>(&report_bytes) {
        Ok(parsed) if parsed.schema_version == OFFICE_WORKER_SCHEMA_VERSION => parsed,
        _ => {
            return IsolatedOfficeExecution {
                result: Err(VibexError::process(
                    office_codes::WORKER_PROTOCOL_FAILED,
                    "Office worker report schema mismatch or malformed JSON",
                )),
                disposition: OfficeWorkerDisposition::ProtocolFailure,
                duration_ms: started.elapsed().as_millis() as u64,
                child_started: true,
                child_reaped: true,
            };
        }
    };

    if let Some(error) = report.error {
        return IsolatedOfficeExecution {
            result: Err(error),
            disposition: OfficeWorkerDisposition::CleanExit,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: true,
            child_reaped: true,
        };
    }

    let Some(payload) = report.payload else {
        return IsolatedOfficeExecution {
            result: Err(VibexError::process(
                office_codes::WORKER_PROTOCOL_FAILED,
                "Office worker report contained neither payload nor error",
            )),
            disposition: OfficeWorkerDisposition::ProtocolFailure,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: true,
            child_reaped: true,
        };
    };

    match hydrate_worker_output(payload, temp_dir.path()) {
        Ok(output) => IsolatedOfficeExecution {
            result: Ok(output),
            disposition: OfficeWorkerDisposition::CleanExit,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: true,
            child_reaped: true,
        },
        Err(err) => IsolatedOfficeExecution {
            result: Err(err),
            disposition: OfficeWorkerDisposition::ProtocolFailure,
            duration_ms: started.elapsed().as_millis() as u64,
            child_started: true,
            child_reaped: true,
        },
    }
}

fn execute_worker_request(
    request_path: &Path,
    output_dir: &Path,
) -> VibexResult<WorkerReportPayload> {
    let req_bytes = read_regular_file_nofollow_bounded(request_path, MAX_WORKER_REPORT_BYTES)
        .map_err(|_| {
            VibexError::process(
                office_codes::WORKER_PROTOCOL_FAILED,
                "Office worker could not read request envelope",
            )
        })?;
    let job: OfficeWorkerJob = serde_json::from_slice(&req_bytes).map_err(|_| {
        VibexError::process(
            office_codes::WORKER_PROTOCOL_FAILED,
            "Office worker request JSON is malformed",
        )
    })?;

    match job {
        OfficeWorkerJob::PreflightAndOpen {
            document_path,
            instantiate_template_as_new,
        } => {
            let bytes = read_office_source_file(&document_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
            let session = OfficeDocumentSession::open_bytes(
                None,
                None,
                None,
                bytes,
                instantiate_template_as_new,
                None,
            )?;
            let snapshot = session.snapshot()?;
            let metafile_info = if let Ok(meta) = session.read_metafile() {
                let artifact_name = "metafile.svg".to_owned();
                write_bytes_atomic(&output_dir.join(&artifact_name), &meta.svg_bytes).map_err(
                    |_| {
                        VibexError::process(
                            office_codes::WORKER_PROTOCOL_FAILED,
                            "Office worker could not write metafile SVG output",
                        )
                    },
                )?;
                Some(WorkerMetafileInfo {
                    kind: meta.kind,
                    width_px: meta.width_px,
                    height_px: meta.height_px,
                    omitted_records: meta.omitted_records,
                    artifact_name,
                })
            } else {
                None
            };
            Ok(WorkerReportPayload::Opened {
                snapshot: Box::new(snapshot),
                metafile_info,
            })
        }
        OfficeWorkerJob::RenderPage {
            document_path,
            target,
            scale,
        } => {
            let bytes = read_office_source_file(&document_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
            let mut session =
                OfficeDocumentSession::open_bytes(None, None, None, bytes, false, None)?;
            let rendered = session.render_target(&target, scale)?;
            let artifact_name = "rendered.png".to_owned();
            write_bytes_atomic(&output_dir.join(&artifact_name), &rendered.png_bytes).map_err(
                |_| {
                    VibexError::process(
                        office_codes::WORKER_PROTOCOL_FAILED,
                        "Office worker could not write rendered PNG artifact",
                    )
                },
            )?;
            Ok(WorkerReportPayload::Rendered {
                target_key: rendered.target_key,
                width_px: rendered.width_px,
                height_px: rendered.height_px,
                page_width_pt: rendered.page_width_pt,
                page_height_pt: rendered.page_height_pt,
                artifact_name,
                interactive_boxes: rendered.interactive_boxes,
                font_substitutions: rendered.font_substitutions,
            })
        }
        OfficeWorkerJob::ExportPdf { document_path } => {
            let bytes = read_office_source_file(&document_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
            let session = OfficeDocumentSession::open_bytes(None, None, None, bytes, false, None)?;
            let (pdf_bytes, warnings) = session.export_pdf_bytes()?;
            let artifact_name = "export.pdf".to_owned();
            write_bytes_atomic(&output_dir.join(&artifact_name), &pdf_bytes).map_err(|_| {
                VibexError::process(
                    office_codes::WORKER_PROTOCOL_FAILED,
                    "Office worker could not write exported PDF artifact",
                )
            })?;
            Ok(WorkerReportPayload::ExportedPdf {
                artifact_name,
                warnings,
            })
        }
        OfficeWorkerJob::ConvertMetafile { document_path } => {
            let bytes = read_office_source_file(&document_path, OFFICE_MAX_COMPACT_SOURCE_BYTES)?;
            let payload = convert_metafile_to_svg(&bytes)?;
            let artifact_name = "metafile.svg".to_owned();
            write_bytes_atomic(&output_dir.join(&artifact_name), &payload.svg_bytes).map_err(
                |_| {
                    VibexError::process(
                        office_codes::WORKER_PROTOCOL_FAILED,
                        "Office worker could not write metafile SVG artifact",
                    )
                },
            )?;
            Ok(WorkerReportPayload::ConvertedMetafile(WorkerMetafileInfo {
                kind: payload.kind,
                width_px: payload.width_px,
                height_px: payload.height_px,
                omitted_records: payload.omitted_records,
                artifact_name,
            }))
        }
        OfficeWorkerJob::DiffRevisions {
            base_path,
            revised_path,
        } => {
            let base = read_office_source_file(&base_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
            let revised = read_office_source_file(&revised_path, OFFICE_MAX_OOXML_SOURCE_BYTES)?;
            let diff = diff_office_revisions(&base, &revised)?;
            Ok(WorkerReportPayload::DiffSummary(Box::new(diff)))
        }
    }
}

fn hydrate_worker_output(
    payload: WorkerReportPayload,
    output_dir: &Path,
) -> VibexResult<OfficeWorkerOutput> {
    match payload {
        WorkerReportPayload::Opened {
            snapshot,
            metafile_info,
        } => {
            let metafile = match metafile_info {
                Some(info) => {
                    let svg_bytes = read_artifact(
                        output_dir,
                        &info.artifact_name,
                        OFFICE_MAX_METAFILE_SVG_BYTES,
                    )?;
                    Some(OfficeMetafilePayload {
                        kind: info.kind,
                        width_px: info.width_px,
                        height_px: info.height_px,
                        svg_bytes,
                        omitted_records: info.omitted_records,
                    })
                }
                None => None,
            };
            Ok(OfficeWorkerOutput::Opened { snapshot, metafile })
        }
        WorkerReportPayload::Rendered {
            target_key,
            width_px,
            height_px,
            page_width_pt,
            page_height_pt,
            artifact_name,
            interactive_boxes,
            font_substitutions,
        } => {
            let png_bytes = read_artifact(output_dir, &artifact_name, MAX_WORKER_ARTIFACT_BYTES)?;
            Ok(OfficeWorkerOutput::Rendered(Box::new(
                OfficeRenderedImage {
                    target_key,
                    width_px,
                    height_px,
                    page_width_pt,
                    page_height_pt,
                    png_bytes,
                    interactive_boxes,
                    font_substitutions,
                },
            )))
        }
        WorkerReportPayload::ExportedPdf {
            artifact_name,
            warnings,
        } => {
            let pdf_bytes = read_artifact(output_dir, &artifact_name, MAX_WORKER_ARTIFACT_BYTES)?;
            Ok(OfficeWorkerOutput::ExportedPdf {
                pdf_bytes,
                warnings,
            })
        }
        WorkerReportPayload::ConvertedMetafile(info) => {
            let svg_bytes = read_artifact(
                output_dir,
                &info.artifact_name,
                OFFICE_MAX_METAFILE_SVG_BYTES,
            )?;
            Ok(OfficeWorkerOutput::ConvertedMetafile(
                OfficeMetafilePayload {
                    kind: info.kind,
                    width_px: info.width_px,
                    height_px: info.height_px,
                    svg_bytes,
                    omitted_records: info.omitted_records,
                },
            ))
        }
        WorkerReportPayload::DiffSummary(summary) => Ok(OfficeWorkerOutput::DiffSummary(summary)),
    }
}

fn read_artifact(output_dir: &Path, file_name: &str, max_bytes: usize) -> VibexResult<Vec<u8>> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name == "."
        || file_name == ".."
    {
        return Err(VibexError::process(
            office_codes::WORKER_PROTOCOL_FAILED,
            "Office worker artifact name contained disallowed path separators",
        ));
    }
    read_regular_file_nofollow_bounded(&output_dir.join(file_name), max_bytes).map_err(|_| {
        VibexError::process(
            office_codes::WORKER_PROTOCOL_FAILED,
            "Office worker output artifact failed regular-file verification",
        )
    })
}

fn resolve_worker_executable(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_path_buf());
    }
    if let Some(env_bin) = std::env::var_os("VIBEX_OFFICE_WORKER_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        && env_bin.is_file()
    {
        return Some(env_bin);
    }

    let exe_name = if cfg!(windows) {
        "vibex-office-worker.exe"
    } else {
        "vibex-office-worker"
    };

    if let Ok(current) = std::env::current_exe() {
        if let Some(dir) = current.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            if let Some(parent_dir) = dir.parent() {
                let target_bin = parent_dir.join(exe_name);
                if target_bin.is_file() {
                    return Some(target_bin);
                }
            }
        }
        return Some(current);
    }
    None
}

fn reap_child(child: &mut Child, kill_first: bool) {
    if kill_first {
        let _ = child.kill();
    }
    let _ = child.wait();
}

pub fn office_worker_temp_base_dir() -> PathBuf {
    #[cfg(windows)]
    let home_env = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));

    if let Some(tmpdir) = std::env::var_os("TMPDIR").and_then(non_empty_absolute_path) {
        return tmpdir;
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_path) {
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
    std::env::temp_dir()
}

fn non_empty_absolute_path(raw: std::ffi::OsString) -> Option<PathBuf> {
    if raw.is_empty() || raw.to_str().is_some_and(|s| s.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

struct OfficeWorkerTempDir(PathBuf);

impl OfficeWorkerTempDir {
    fn create() -> io::Result<Self> {
        let base_dir = office_worker_temp_base_dir();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let counter = WORKER_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = base_dir.join(format!(
            "vibex-office-worker-{}-{timestamp}-{counter}",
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
            if let Err(err) = fs::set_permissions(&path, fs::Permissions::from_mode(0o700)) {
                let _ = fs::remove_dir_all(&path);
                return Err(err);
            }
        }
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for OfficeWorkerTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_regular_file_nofollow_nonblock(path: &Path) -> io::Result<(fs::File, fs::Metadata)> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Office worker file must be a regular non-symlink file",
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
        options.custom_flags(0x0100 | 0x0004);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Office worker file must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (meta.dev(), meta.ino()) != (lstat.dev(), lstat.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Office worker file inode changed during open",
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
            "Office worker file exceeded maximum byte budget",
        ));
    }
    let initial_cap = meta.len().min(max_bytes as u64).min(1024 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Office worker file exceeded maximum byte budget",
        ));
    }
    Ok(bytes)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "atomic output path must include a file name",
            )
        })?;

    let pid = std::process::id();
    let mut created = None;
    for _ in 0..MAX_WORKER_TEMP_ATTEMPTS {
        let seq = WORKER_ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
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
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(err);
                    }
                }
                created = Some((candidate, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    let (tmp_path, mut file) = created.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate unique temporary worker file",
        )
    })?;
    let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

trait RedactedVibexErrorExt {
    fn path_safe_redaction_check(&mut self);
}

impl RedactedVibexErrorExt for VibexError {
    fn path_safe_redaction_check(&mut self) {
        self.correlation_id = None;
        self.diagnostics.retain(|diag| {
            matches!(diag.key.as_str(), "engine" | "kind" | "disposition")
                && !diag.value.contains('/')
                && !diag.value.contains('\\')
        });
    }
}
