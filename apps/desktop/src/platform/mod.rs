use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

#[cfg(target_os = "linux")]
use std::{borrow::Cow, collections::BTreeSet};

use gpui::App;
use vibex_core::{VibexError, VibexResult};

#[cfg(target_os = "linux")]
pub mod bounded_text;
mod http;

// Only the regression tests name the client type; production code reaches it
// through `http::client`.
#[cfg(test)]
pub(crate) use http::ReqwestHttpClient;

pub const DESKTOP_UI_STATE_FILE: &str = "desktop-ui-state.json";

/// The GPUI application entry point for the desktop shell.
///
/// Linux gets a platform wrapper that keeps the process font database bounded
/// (see [`bounded_text`]); every other platform uses the stock one. The HTTP
/// client is installed here rather than per surface: GPUI's asset loader reads
/// it from the application, and the platform constructor leaves it refusing
/// every request, which is what kept remote Markdown images from loading.
pub fn application() -> gpui::Application {
    #[cfg(target_os = "linux")]
    let application = gpui::Application::with_platform(bounded_text::platform());
    #[cfg(not(target_os = "linux"))]
    let application = gpui_platform::application();
    application.with_http_client(http::client())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StorageUsage {
    pub database_bytes: u64,
    pub session_bytes: u64,
    pub terminal_bytes: u64,
    pub attachment_bytes: u64,
    pub diagnostic_bytes: u64,
    pub agent_installation_bytes: u64,
    pub other_bytes: u64,
}

impl StorageUsage {
    pub const fn total_bytes(self) -> u64 {
        self.database_bytes
            .saturating_add(self.session_bytes)
            .saturating_add(self.terminal_bytes)
            .saturating_add(self.attachment_bytes)
            .saturating_add(self.diagnostic_bytes)
            .saturating_add(self.agent_installation_bytes)
            .saturating_add(self.other_bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeSurfaceCapabilities {
    pub pdf_preview: bool,
    pub office_preview: bool,
}

impl NativeSurfaceCapabilities {
    pub const FOUNDATION: Self = Self {
        pdf_preview: false,
        office_preview: false,
    };
}

pub trait NativeSurfaceHost: Send + Sync {
    fn capabilities(&self) -> NativeSurfaceCapabilities;
}

#[derive(Debug, Default)]
pub struct FoundationNativeSurfaceHost;

impl NativeSurfaceHost for FoundationNativeSurfaceHost {
    fn capabilities(&self) -> NativeSurfaceCapabilities {
        NativeSurfaceCapabilities::FOUNDATION
    }
}

pub fn ui_state_path(home: &Path) -> PathBuf {
    home.join(DESKTOP_UI_STATE_FILE)
}

pub fn storage_usage(home: &Path) -> VibexResult<StorageUsage> {
    ensure_existing_absolute_path(home)?;
    let mut usage = StorageUsage::default();
    collect_storage_usage(home, home, &mut usage).map_err(|error| {
        VibexError::storage(
            "desktop_storage_usage_failed",
            "failed to inspect desktop storage usage",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })?;
    Ok(usage)
}

fn collect_storage_usage(root: &Path, path: &Path, usage: &mut StorageUsage) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_storage_usage(root, &path, usage)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let bytes = entry.metadata()?.len();
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let folded = relative.to_string_lossy().to_ascii_lowercase();
        match storage_bucket(&folded) {
            StorageBucket::Database => {
                usage.database_bytes = usage.database_bytes.saturating_add(bytes)
            }
            StorageBucket::Attachment => {
                usage.attachment_bytes = usage.attachment_bytes.saturating_add(bytes)
            }
            StorageBucket::Diagnostic => {
                usage.diagnostic_bytes = usage.diagnostic_bytes.saturating_add(bytes)
            }
            StorageBucket::AgentInstallation => {
                usage.agent_installation_bytes =
                    usage.agent_installation_bytes.saturating_add(bytes)
            }
            StorageBucket::Terminal => {
                usage.terminal_bytes = usage.terminal_bytes.saturating_add(bytes)
            }
            StorageBucket::Session => {
                usage.session_bytes = usage.session_bytes.saturating_add(bytes)
            }
            StorageBucket::Other => usage.other_bytes = usage.other_bytes.saturating_add(bytes),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StorageBucket {
    Database,
    Session,
    Terminal,
    Attachment,
    Diagnostic,
    AgentInstallation,
    Other,
}

fn storage_bucket(relative_path: &str) -> StorageBucket {
    if relative_path.ends_with("vibex.db")
        || relative_path.ends_with("vibex.db-wal")
        || relative_path.ends_with("vibex.db-shm")
    {
        StorageBucket::Database
    } else if relative_path == "acp-agents" || relative_path.starts_with("acp-agents/") {
        StorageBucket::AgentInstallation
    } else if relative_path.contains("attachment") || relative_path.contains("upload") {
        StorageBucket::Attachment
    } else if relative_path.contains("diagnostic")
        || relative_path.contains("backup")
        || relative_path.contains("log")
    {
        StorageBucket::Diagnostic
    } else if relative_path.contains("terminal") || relative_path.contains("pty") {
        StorageBucket::Terminal
    } else if relative_path.contains("session") || relative_path.contains("transcript") {
        StorageBucket::Session
    } else {
        StorageBucket::Other
    }
}

static LAUNCH_AT_LOGIN_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn write_launch_at_login_file_atomic(target: &Path, contents: &str) -> io::Result<()> {
    use std::ffi::OsString;
    use std::io::Write as _;
    use std::sync::atomic::Ordering;

    let Some(file_name) = target.file_name().filter(|name| !name.is_empty()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "launch-at-login path must include a file name",
        ));
    };
    if let Some(parent) = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = LAUNCH_AT_LOGIN_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = target.with_file_name(tmp_name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => {
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temp file for launch-at-login entry",
        ));
    };

    let write_result = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    if let Err(error) = rename_launch_at_login_replacing(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    Ok(())
}

fn rename_launch_at_login_replacing(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

pub fn set_launch_at_login(enabled: bool, application_id: &str) -> VibexResult<()> {
    let target = launch_at_login_path(application_id)?;
    if !enabled {
        match fs::remove_file(&target) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(VibexError::storage(
                    "desktop_launch_at_login_remove_failed",
                    "failed to disable launch at login",
                )
                .with_diagnostic("errorKind", format!("{:?}", error.kind())));
            }
        }
    }
    let executable = env::current_exe().map_err(|error| {
        VibexError::process(
            "desktop_launch_at_login_executable_failed",
            "failed to resolve the Vibex executable",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })?;
    if let Some(parent) = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            VibexError::storage(
                "desktop_launch_at_login_directory_failed",
                "failed to prepare the launch-at-login directory",
            )
            .with_diagnostic("errorKind", format!("{:?}", error.kind()))
        })?;
    }
    let contents = String::from_utf8(launch_at_login_contents(&executable, application_id))
        .map_err(|_| {
            VibexError::storage(
                "desktop_launch_at_login_write_failed",
                "failed to enable launch at login",
            )
        })?;
    write_launch_at_login_file_atomic(&target, &contents).map_err(|error| {
        VibexError::storage(
            "desktop_launch_at_login_write_failed",
            "failed to enable launch at login",
        )
        .with_diagnostic("errorKind", format!("{:?}", error.kind()))
    })
}

pub fn launch_at_login_enabled(application_id: &str) -> bool {
    launch_at_login_path(application_id).is_ok_and(|path| path.is_file())
}

fn launch_at_login_path(application_id: &str) -> VibexResult<PathBuf> {
    if application_id.is_empty()
        || !application_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
    {
        return Err(VibexError::validation(
            "desktop_launch_at_login_application_id_invalid",
            "application id is invalid",
        ));
    }
    #[cfg(target_os = "linux")]
    {
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .ok_or_else(|| {
                VibexError::storage(
                    "desktop_launch_at_login_home_missing",
                    "desktop configuration directory is unavailable",
                )
            })?;
        Ok(config
            .join("autostart")
            .join(format!("{application_id}.desktop")))
    }
    #[cfg(target_os = "macos")]
    {
        let home = env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            VibexError::storage(
                "desktop_launch_at_login_home_missing",
                "home directory is unavailable",
            )
        })?;
        Ok(home
            .join("Library/LaunchAgents")
            .join(format!("{application_id}.plist")))
    }
    #[cfg(target_os = "windows")]
    {
        let app_data = env::var_os("APPDATA").map(PathBuf::from).ok_or_else(|| {
            VibexError::storage(
                "desktop_launch_at_login_home_missing",
                "application data directory is unavailable",
            )
        })?;
        Ok(app_data
            .join("Microsoft/Windows/Start Menu/Programs/Startup")
            .join(format!("{application_id}.cmd")))
    }
}

#[cfg(target_os = "linux")]
fn launch_at_login_contents(executable: &Path, _: &str) -> Vec<u8> {
    format!(
        "[Desktop Entry]\nType=Application\nName=Vibex\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        desktop_exec_escape(&executable.to_string_lossy())
    )
    .into_bytes()
}

#[cfg(target_os = "linux")]
fn desktop_exec_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%")
}

#[cfg(target_os = "macos")]
fn launch_at_login_contents(executable: &Path, application_id: &str) -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>{application_id}</string><key>ProgramArguments</key><array><string>{}</string></array><key>RunAtLoad</key><true/></dict></plist>\n",
        xml_escape(&executable.to_string_lossy())
    )
    .into_bytes()
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "windows")]
fn launch_at_login_contents(executable: &Path, _: &str) -> Vec<u8> {
    format!(
        "@echo off\r\nstart \"\" \"{}\"\r\n",
        windows_batch_escape(&executable.to_string_lossy())
    )
    .into_bytes()
}

#[cfg(any(target_os = "windows", test))]
fn windows_batch_escape(value: &str) -> String {
    value.replace('%', "%%")
}

pub fn platform_font_fallbacks() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &[
            ".SystemUIFont",
            "PingFang SC",
            "Hiragino Sans",
            "sans-serif",
        ]
    }
    #[cfg(target_os = "windows")]
    {
        &["Segoe UI", "Microsoft YaHei UI", "sans-serif"]
    }
    #[cfg(target_os = "linux")]
    {
        &[
            "Inter Variable",
            "Noto Sans CJK SC",
            "DejaVu Sans",
            "sans-serif",
        ]
    }
}

/// Loads only the selected system font families into GPUI.
///
/// Linux GPUI starts with an empty font database so calling this function does
/// not fall back to loading every font installed on the machine. Fontconfig
/// resolves the requested family to its matching files, and those files alone
/// are copied into the process.
pub fn load_selected_font_families(cx: &mut App, families: &[&str]) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let mut paths = Vec::new();
        let mut seen_paths = BTreeSet::new();
        for family in families {
            for path in system_font_paths(family) {
                if seen_paths.insert(path.clone()) {
                    paths.push(path);
                }
            }
        }

        if paths.is_empty() {
            return Ok(());
        }

        let mut font_data = Vec::new();
        let mut paths_to_mark = Vec::new();
        for path in paths {
            if cx
                .try_global::<LoadedSystemFontPaths>()
                .is_some_and(|loaded| loaded.0.contains(&path))
            {
                continue;
            }
            let data = read_system_font_file(&path).map_err(|error| {
                format!("failed to read system font {}: {error}", path.display())
            })?;
            font_data.push(Cow::Owned(data));
            paths_to_mark.push(path);
        }

        if font_data.is_empty() {
            return Ok(());
        }

        cx.text_system()
            .add_fonts(font_data)
            .map_err(|error| format!("failed to load selected system fonts: {error}"))?;
        cx.default_global::<LoadedSystemFontPaths>()
            .0
            .extend(paths_to_mark);
        // Adding fonts advances TextSystem's font_generation; force a full
        // redraw so gpui-fast does not reuse retained prepaint ranges from the
        // previous generation (where `reuse_layouts` returns early and trips
        // `a reused prepaint range changed length` in debug builds).
        cx.refresh_windows();
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (cx, families);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct LoadedSystemFontPaths(BTreeSet<PathBuf>);

#[cfg(target_os = "linux")]
impl gpui::Global for LoadedSystemFontPaths {}

#[cfg(target_os = "linux")]
fn system_font_match_patterns(family: &str) -> [String; 6] {
    [
        family.to_string(),
        format!("{family}:weight=medium"),
        format!("{family}:weight=semibold"),
        format!("{family}:weight=bold"),
        format!("{family}:slant=italic"),
        format!("{family}:weight=bold:slant=italic"),
    ]
}

#[cfg(target_os = "linux")]
fn system_font_paths(family: &str) -> Vec<PathBuf> {
    let family = family.trim();
    if family.is_empty()
        || family.len() > 160
        || family.chars().any(char::is_control)
        || is_bundled_font_family(family)
        || is_generic_font_family(family)
    {
        return Vec::new();
    }

    let mut paths = BTreeSet::new();
    for pattern in system_font_match_patterns(family) {
        if let Some(path) = fc_match_path(&pattern, family) {
            paths.insert(path);
        }
    }

    paths.into_iter().collect()
}

#[cfg(target_os = "linux")]
fn build_fc_match_command(pattern: &str) -> Command {
    let mut command = Command::new("fc-match");
    command
        .args(["--format=%{family}\t%{file}\n", "--", pattern])
        .stdin(Stdio::null());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
}

#[cfg(target_os = "linux")]
const MAX_SYSTEM_FONT_FILE_BYTES: usize = 128 * 1024 * 1024;
#[cfg(target_os = "linux")]
const FONTCONFIG_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
#[cfg(target_os = "linux")]
const FONTCONFIG_FC_MATCH_MAX_STDOUT_BYTES: usize = 64 * 1024;
#[cfg(target_os = "linux")]
const FONTCONFIG_FC_LIST_MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024;

#[cfg(target_os = "linux")]
fn read_system_font_file(path: &Path) -> io::Result<Vec<u8>> {
    read_system_font_file_bounded(path, MAX_SYSTEM_FONT_FILE_BYTES)
}

#[cfg(target_os = "linux")]
fn read_system_font_file_bounded(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // Do NOT pass `O_NOFOLLOW`: on NixOS and Debian/Ubuntu, system font paths
    // returned by `fc-match` are routinely symlinks to regular font files.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "system font path is not a regular file",
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("system font file exceeds maximum size of {max_bytes} bytes"),
        ));
    }

    let initial_cap = (meta.len() as usize).min(max_bytes).min(1024 * 1024);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("system font file exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

#[cfg(target_os = "linux")]
fn kill_and_reap_fontconfig_child(child: &mut Child) {
    if let Ok(pgid) = libc::pid_t::try_from(child.id())
        && pgid > 1
    {
        // SAFETY: `child` was placed in its own process group (`pgid == child.id()`)
        // via `CommandExt::process_group(0)` and has not been reaped yet, so `-pgid`
        // targets only this probe group and `pgid > 1` never signals our own group
        // (`0`) or all processes (`-1`).
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(target_os = "linux")]
fn drain_bounded_pipe<R: io::Read>(mut reader: R, max_bytes: usize) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut scratch = [0u8; 8192];
    loop {
        match reader.read(&mut scratch) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(captured.len());
                if remaining > 0 {
                    let take = n.min(remaining);
                    captured.extend_from_slice(&scratch[..take]);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    captured
}

#[cfg(target_os = "linux")]
fn run_bounded_fontconfig_command(
    mut command: Command,
    timeout: std::time::Duration,
    max_stdout_bytes: usize,
) -> Option<Vec<u8>> {
    use std::os::unix::process::CommandExt as _;

    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    let mut child = command.spawn().ok()?;
    let stdout_handle = child
        .stdout
        .take()
        .map(|stdout| std::thread::spawn(move || drain_bounded_pipe(stdout, max_stdout_bytes)));
    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let _ = drain_bounded_pipe(stderr, 0);
        })
    });

    let deadline = std::time::Instant::now() + timeout;
    let mut poll_delay = std::time::Duration::from_millis(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    kill_and_reap_fontconfig_child(&mut child);
                    if let Some(handle) = stdout_handle {
                        let _ = handle.join();
                    }
                    if let Some(handle) = stderr_handle {
                        let _ = handle.join();
                    }
                    return None;
                }
                let sleep_for = poll_delay.min(deadline.saturating_duration_since(now));
                std::thread::sleep(sleep_for);
                poll_delay = (poll_delay * 2).min(std::time::Duration::from_millis(20));
            }
            Err(_) => {
                kill_and_reap_fontconfig_child(&mut child);
                if let Some(handle) = stdout_handle {
                    let _ = handle.join();
                }
                if let Some(handle) = stderr_handle {
                    let _ = handle.join();
                }
                return None;
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if let Some(handle) = stderr_handle {
        let _ = handle.join();
    }

    if !status.success() {
        return None;
    }
    Some(stdout)
}

#[cfg(target_os = "linux")]
fn run_fontconfig_stdout(command: Command, max_stdout_bytes: usize) -> Option<Vec<u8>> {
    run_bounded_fontconfig_command(command, FONTCONFIG_COMMAND_TIMEOUT, max_stdout_bytes)
}

#[cfg(target_os = "linux")]
fn fc_match_path(pattern: &str, requested_family: &str) -> Option<PathBuf> {
    let stdout = run_fontconfig_stdout(
        build_fc_match_command(pattern),
        FONTCONFIG_FC_MATCH_MAX_STDOUT_BYTES,
    )?;

    let line = String::from_utf8_lossy(&stdout);
    let (matched_family, path) = line.lines().next()?.split_once('\t')?;
    if !font_family_matches(requested_family, matched_family) {
        return None;
    }
    let path = PathBuf::from(path.trim());
    path.is_file().then_some(path)
}

#[cfg(target_os = "linux")]
fn font_family_matches(requested: &str, matched: &str) -> bool {
    matched
        .split(',')
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(requested))
}

#[cfg(target_os = "linux")]
fn is_generic_font_family(family: &str) -> bool {
    matches!(
        family.trim().to_ascii_lowercase().as_str(),
        "sans-serif" | "serif" | "monospace" | "cursive" | "fantasy" | "system-ui"
    )
}

#[cfg(target_os = "linux")]
fn is_bundled_font_family(family: &str) -> bool {
    matches!(
        family.trim().to_ascii_lowercase().as_str(),
        "inter variable" | "ibm plex sans" | "lilex"
    )
}

pub fn system_font_families(_cx: &App) -> Vec<String> {
    #[cfg(target_os = "linux")]
    let discovered = discover_system_font_families();
    #[cfg(not(target_os = "linux"))]
    let discovered = _cx.text_system().all_font_names();

    assemble_font_families(
        discovered,
        platform_font_fallbacks(),
        // DirectWrite rejects the bundled WOFF2 `Inter Variable` faces, so on
        // Windows only advertise it when the system actually has it installed.
        cfg!(not(target_os = "windows")),
        crate::theme::default_mono_font_family().as_ref(),
    )
}

fn assemble_font_families(
    discovered: impl IntoIterator<Item = String>,
    fallbacks: &[&str],
    include_bundled_interface_font: bool,
    default_mono: &str,
) -> Vec<String> {
    normalize_font_families(
        discovered
            .into_iter()
            .chain(fallbacks.iter().map(|name| (*name).to_string()))
            .chain(include_bundled_interface_font.then(|| "Inter Variable".to_string()))
            .chain([default_mono.to_string()]),
    )
}

#[cfg(target_os = "linux")]
fn build_fc_list_command() -> Command {
    let mut command = Command::new("fc-list");
    command.args(["--format=%{family}\n"]).stdin(Stdio::null());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
}

#[cfg(target_os = "linux")]
fn discover_system_font_families() -> Vec<String> {
    // This asks fontconfig for names only. The child process may inspect its
    // own caches, but no font files are loaded into Vibex's address space until
    // the user selects a family through `load_selected_font_families`.
    let Some(stdout) =
        run_fontconfig_stdout(build_fc_list_command(), FONTCONFIG_FC_LIST_MAX_STDOUT_BYTES)
    else {
        return Vec::new();
    };

    String::from_utf8_lossy(&stdout)
        .lines()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|family| !family.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalOpenTool {
    pub id: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct ExternalOpenToolDefinition {
    id: &'static str,
    label: &'static str,
    commands: &'static [&'static str],
    mac_apps: &'static [&'static str],
}

const EXTERNAL_OPEN_TOOLS: &[ExternalOpenToolDefinition] = &[
    ExternalOpenToolDefinition {
        id: "vscode",
        label: "VS Code",
        commands: &["code"],
        mac_apps: &["Visual Studio Code"],
    },
    ExternalOpenToolDefinition {
        id: "vscode_insiders",
        label: "VS Code Insiders",
        commands: &["code-insiders"],
        mac_apps: &["Visual Studio Code - Insiders"],
    },
    ExternalOpenToolDefinition {
        id: "cursor",
        label: "Cursor",
        commands: &["cursor"],
        mac_apps: &["Cursor"],
    },
    ExternalOpenToolDefinition {
        id: "windsurf",
        label: "Windsurf",
        commands: &["windsurf"],
        mac_apps: &["Windsurf"],
    },
    ExternalOpenToolDefinition {
        id: "zed",
        label: "Zed",
        commands: &["zed"],
        mac_apps: &["Zed"],
    },
    ExternalOpenToolDefinition {
        id: "intellij",
        label: "IntelliJ IDEA",
        commands: &["idea"],
        mac_apps: &["IntelliJ IDEA Ultimate", "IntelliJ IDEA"],
    },
    ExternalOpenToolDefinition {
        id: "webstorm",
        label: "WebStorm",
        commands: &["webstorm"],
        mac_apps: &["WebStorm"],
    },
    ExternalOpenToolDefinition {
        id: "pycharm",
        label: "PyCharm",
        commands: &["pycharm"],
        mac_apps: &["PyCharm"],
    },
    ExternalOpenToolDefinition {
        id: "goland",
        label: "GoLand",
        commands: &["goland"],
        mac_apps: &["GoLand"],
    },
    ExternalOpenToolDefinition {
        id: "rustrover",
        label: "RustRover",
        commands: &["rustrover"],
        mac_apps: &["RustRover"],
    },
    ExternalOpenToolDefinition {
        id: "clion",
        label: "CLion",
        commands: &["clion"],
        mac_apps: &["CLion"],
    },
    ExternalOpenToolDefinition {
        id: "phpstorm",
        label: "PhpStorm",
        commands: &["phpstorm"],
        mac_apps: &["PhpStorm"],
    },
    ExternalOpenToolDefinition {
        id: "rider",
        label: "Rider",
        commands: &["rider"],
        mac_apps: &["Rider"],
    },
    ExternalOpenToolDefinition {
        id: "fleet",
        label: "Fleet",
        commands: &["fleet"],
        mac_apps: &["Fleet"],
    },
    ExternalOpenToolDefinition {
        id: "sublime_text",
        label: "Sublime Text",
        commands: &["subl"],
        mac_apps: &["Sublime Text"],
    },
    ExternalOpenToolDefinition {
        id: "xcode",
        label: "Xcode",
        commands: &["xed"],
        mac_apps: &["Xcode"],
    },
];

/// The tools detected on this machine, probed once per process.
///
/// Detection walks every `PATH` directory for every candidate name, and on
/// Windows `PATHEXT` turns each program into a dozen more names, so a single
/// probe is thousands of `is_file` lookups. The Files panel asks for this list
/// while its header renders; repeating the walk per frame is what made the
/// panel hitch as it opened, so the first answer is kept and every later
/// question is a read of it. A tool installed while Vibex runs is picked up on
/// the next launch.
static DETECTED_EXTERNAL_OPEN_TOOLS: OnceLock<Vec<ExternalOpenTool>> = OnceLock::new();

/// The external editors and project tools installed on this machine.
///
/// Cheap after the first call, which is the one that probes. Warm the cache
/// with [`warm_external_open_tools`] rather than letting a render pay for it.
pub fn available_external_tools() -> &'static [ExternalOpenTool] {
    DETECTED_EXTERNAL_OPEN_TOOLS.get_or_init(detect_external_tools)
}

/// Probes for the installed tools ahead of the first render that asks for them.
///
/// The probe blocks on the filesystem and the panel that reads the list renders
/// on the frame it opens, so call this from the background executor at startup.
pub fn warm_external_open_tools() {
    let _ = available_external_tools();
}

fn detect_external_tools() -> Vec<ExternalOpenTool> {
    EXTERNAL_OPEN_TOOLS
        .iter()
        .filter(|tool| {
            tool.commands
                .iter()
                .any(|command| find_executable(command).is_some())
                || find_mac_application(tool.mac_apps).is_some()
        })
        .map(|tool| ExternalOpenTool {
            id: tool.id,
            label: tool.label,
        })
        .collect()
}

pub fn reveal_path_in_file_manager(path: &Path) -> VibexResult<()> {
    ensure_existing_absolute_path(path)?;
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("open");
        if path.is_dir() {
            command.arg(path);
        } else {
            command.args(["-R"]).arg(path);
        }
        spawn_open_command(
            &mut command,
            "file_open_file_manager_failed",
            "failed to open path in the file manager",
        )
    }
    #[cfg(target_os = "windows")]
    {
        let mut command = Command::new("explorer");
        if path.is_dir() {
            command.arg(path);
        } else {
            command.arg(format!("/select,{}", path.display()));
        }
        spawn_open_command(
            &mut command,
            "file_open_file_manager_failed",
            "failed to open path in the file manager",
        )
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().ok_or_else(|| {
                VibexError::validation(
                    "file_open_file_manager_parent_missing",
                    "path does not have a parent directory",
                )
            })?
        };
        open_path_with_default_app(target)
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_default_app_open_command(path: &Path) -> Command {
    let mut command = Command::new("rundll32.exe");
    command.arg("url.dll,FileProtocolHandler").arg(path);
    command
}

#[cfg(any(target_os = "windows", test))]
fn windows_native_terminal_command(cwd: &Path) -> Command {
    let mut command = Command::new("cmd");
    command
        .current_dir(cwd)
        .args(["/C", "start", "", "cmd.exe"]);
    command
}

pub fn open_path_with_default_app(path: &Path) -> VibexResult<()> {
    ensure_existing_absolute_path(path)?;
    #[cfg(target_os = "macos")]
    {
        spawn_open_command(
            Command::new("open").arg(path),
            "file_open_default_app_failed",
            "failed to open path in the default app",
        )
    }
    #[cfg(target_os = "windows")]
    {
        let mut command = windows_default_app_open_command(path);
        spawn_open_command(
            &mut command,
            "file_open_default_app_failed",
            "failed to open path in the default app",
        )
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        for (program, args) in [
            ("xdg-open", &[][..]),
            ("gio", &["open"][..]),
            ("kde-open", &[][..]),
            ("gnome-open", &[][..]),
        ] {
            let mut command = Command::new(program);
            command.args(args).arg(path);
            configure_detached_open_command(&mut command);
            match command.spawn() {
                Ok(child) => {
                    reap_detached_child(child);
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(VibexError::process(
                        "file_open_default_app_failed",
                        "failed to open path in the default app",
                    )
                    .with_diagnostic("program", program)
                    .with_diagnostic("error", error.to_string()));
                }
            }
        }
        Err(VibexError::process(
            "file_open_default_app_unavailable",
            "no default application opener is available",
        ))
    }
}

/// Opens an already validated HTTP(S) URL in the system browser.  URL scheme,
/// host, and credential checks happen at the management runtime boundary;
/// this helper only performs the platform launch and never creates an embed.
pub fn open_external_url(url: &str) -> VibexResult<()> {
    if url.trim().is_empty() {
        return Err(VibexError::validation(
            "external_url_empty",
            "external URL must not be empty",
        ));
    }
    if url.chars().any(char::is_control) {
        return Err(VibexError::validation(
            "external_url_invalid",
            "external URL must not contain control characters",
        ));
    }
    #[cfg(target_os = "macos")]
    {
        spawn_open_command(
            Command::new("open").arg(url),
            "external_url_open_failed",
            "failed to open URL in the system browser",
        )
    }
    #[cfg(target_os = "windows")]
    {
        spawn_open_command(
            Command::new("rundll32.exe")
                .args(["url.dll,FileProtocolHandler"])
                .arg(url),
            "external_url_open_failed",
            "failed to open URL in the system browser",
        )
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        for program in ["xdg-open", "gio", "kde-open", "gnome-open"] {
            let mut command = Command::new(program);
            if program == "gio" {
                command.arg("open");
            }
            command.arg(url);
            configure_detached_open_command(&mut command);
            match command.spawn() {
                Ok(child) => {
                    reap_detached_child(child);
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(VibexError::process(
                        "external_url_open_failed",
                        "failed to open URL in the system browser",
                    )
                    .with_diagnostic("program", program)
                    .with_diagnostic("error", error.to_string()));
                }
            }
        }
        Err(VibexError::process(
            "external_url_open_unavailable",
            "no system browser opener is available",
        ))
    }
}

pub fn open_native_terminal_for_path(path: &Path) -> VibexResult<()> {
    ensure_existing_absolute_path(path)?;
    let cwd = if path.is_dir() {
        path
    } else {
        path.parent().ok_or_else(|| {
            VibexError::validation(
                "file_open_native_terminal_parent_missing",
                "path does not have a parent directory",
            )
        })?
    };
    #[cfg(target_os = "macos")]
    {
        spawn_open_command(
            Command::new("open").args(["-a", "Terminal"]).arg(cwd),
            "file_open_native_terminal_failed",
            "failed to open the native terminal",
        )
    }
    #[cfg(target_os = "windows")]
    {
        let mut command = windows_native_terminal_command(cwd);
        spawn_open_command(
            &mut command,
            "file_open_native_terminal_failed",
            "failed to open the native terminal",
        )
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let configured = env::var("TERMINAL")
            .ok()
            .filter(|value| !value.trim().is_empty());
        let mut candidates = configured.into_iter().collect::<Vec<_>>();
        candidates.extend(
            [
                "x-terminal-emulator",
                "gnome-terminal",
                "ghostty",
                "kgx",
                "konsole",
                "wezterm",
                "alacritty",
                "kitty",
                "xterm",
            ]
            .into_iter()
            .map(str::to_string),
        );
        candidates.sort();
        candidates.dedup();
        for program in candidates {
            let mut command = Command::new(&program);
            command.current_dir(cwd);
            configure_detached_open_command(&mut command);
            match command.spawn() {
                Ok(child) => {
                    reap_detached_child(child);
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(VibexError::process(
                        "file_open_native_terminal_failed",
                        "failed to open the native terminal",
                    )
                    .with_diagnostic("program", program)
                    .with_diagnostic("error", error.to_string()));
                }
            }
        }
        Err(VibexError::process(
            "file_open_native_terminal_unavailable",
            "no native terminal emulator is available",
        ))
    }
}

pub fn open_path_with_external_tool(tool_id: &str, path: &Path) -> VibexResult<()> {
    ensure_existing_absolute_path(path)?;
    let tool = EXTERNAL_OPEN_TOOLS
        .iter()
        .find(|tool| tool.id == tool_id)
        .ok_or_else(|| {
            VibexError::validation("file_open_tool_unknown", "unknown file open tool")
                .with_diagnostic("toolId", tool_id)
        })?;
    if let Some(executable) = tool
        .commands
        .iter()
        .find_map(|command| find_executable(command))
    {
        return spawn_open_command(
            Command::new(executable).arg(path),
            "file_open_tool_failed",
            "failed to open path with the selected tool",
        );
    }
    #[cfg(target_os = "macos")]
    if let Some(app_name) = find_mac_application(tool.mac_apps) {
        return spawn_open_command(
            Command::new("open")
                .args(["-a", app_name.as_str()])
                .arg(path),
            "file_open_tool_failed",
            "failed to open path with the selected tool",
        );
    }
    Err(VibexError::process(
        "file_open_tool_unavailable",
        "selected open tool is unavailable",
    )
    .with_diagnostic("toolId", tool.id))
}

fn ensure_existing_absolute_path(path: &Path) -> VibexResult<()> {
    if !path.is_absolute() || !path.exists() {
        return Err(VibexError::validation(
            "file_open_path_invalid",
            "file open target must be an existing absolute path",
        ));
    }
    Ok(())
}

fn find_executable(program: &str) -> Option<PathBuf> {
    let program_path = Path::new(program);
    if program_path.components().count() > 1 && program_path.is_file() {
        return Some(program_path.to_path_buf());
    }
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .flat_map(|directory| {
            executable_candidates(program)
                .into_iter()
                .map(move |name| directory.join(name))
        })
        .find(|candidate| candidate.is_file())
}

#[cfg(target_os = "macos")]
fn find_mac_application(app_names: &[&'static str]) -> Option<String> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Ok(home) = env::var("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    for app_name in app_names {
        for root in &roots {
            if root.join(format!("{app_name}.app")).exists() {
                return Some((*app_name).to_string());
            }
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
fn find_mac_application(_: &[&'static str]) -> Option<String> {
    None
}

#[cfg(target_os = "windows")]
fn executable_candidates(program: &str) -> Vec<String> {
    if Path::new(program).extension().is_some() {
        return vec![program.to_string()];
    }
    env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(|extension| format!("{program}{extension}"))
        .chain(std::iter::once(program.to_string()))
        .collect()
}

#[cfg(not(target_os = "windows"))]
fn executable_candidates(program: &str) -> Vec<String> {
    vec![program.to_string()]
}

fn configure_detached_open_command(command: &mut Command) {
    suppress_child_console_window(command);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
}

fn reap_detached_child(child: Child) {
    #[cfg(unix)]
    {
        let mut child = child;
        let _ = std::thread::Builder::new()
            .name("vibex-open-reaper".to_string())
            .spawn(move || {
                let _ = child.wait();
            });
    }

    #[cfg(not(unix))]
    let _ = child;
}

fn spawn_open_command(
    command: &mut Command,
    code: &'static str,
    message: &'static str,
) -> VibexResult<()> {
    configure_detached_open_command(command);
    command.spawn().map(reap_detached_child).map_err(|error| {
        VibexError::process(code, message).with_diagnostic("error", error.to_string())
    })
}

/// Keep spawned helpers such as `rundll32.exe` or the outer `cmd.exe /C start`
/// launcher from allocating a visible console window while the desktop app runs
/// as a GUI-subsystem binary. For the native terminal launcher, `start "" cmd.exe`
/// still opens the visible terminal window the user asked for.
fn suppress_child_console_window(command: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt as _;

        command.creation_flags(0x0800_0000);
    }

    #[cfg(not(target_os = "windows"))]
    let _ = command;
}

fn normalize_font_families(fonts: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut by_folded_name = BTreeMap::new();
    for font in fonts {
        let name = font.trim();
        if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
            continue;
        }
        by_folded_name
            .entry(name.to_lowercase())
            .or_insert_with(|| name.to_string());
    }
    by_folded_name.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foundation_native_surfaces_fail_truthfully() {
        let host = FoundationNativeSurfaceHost;
        assert_eq!(host.capabilities(), NativeSurfaceCapabilities::FOUNDATION);
    }

    /// Detection walks `PATH` for every candidate name of every tool, which on
    /// Windows is thousands of `is_file` lookups. The Files panel header asks
    /// for the list while it renders, so the walk has to happen once and every
    /// later question has to read the same answer: two calls that hand back
    /// different slices are two walks, and that is the frame the panel hitches
    /// on.
    #[test]
    fn the_installed_tool_list_is_probed_once_and_then_reused() {
        warm_external_open_tools();
        let warmed = available_external_tools();
        let again = available_external_tools();
        assert!(
            std::ptr::eq(warmed, again),
            "a later call re-probed the filesystem instead of reusing the first result"
        );
    }

    #[test]
    fn font_families_are_bounded_sorted_and_case_insensitively_unique() {
        assert_eq!(
            normalize_font_families([
                " Noto Sans ".to_string(),
                "inter variable".to_string(),
                "Inter Variable".to_string(),
                "".to_string(),
                "bad\nfont".to_string(),
            ]),
            vec!["inter variable".to_string(), "Noto Sans".to_string()]
        );
    }

    #[test]
    fn assemble_font_families_omits_bundled_inter_when_not_supported_by_platform() {
        let windows_stock = assemble_font_families(
            ["Segoe UI".to_string(), "Microsoft YaHei UI".to_string()],
            &["Segoe UI", "Microsoft YaHei UI"],
            false,
            "Consolas",
        );
        assert!(
            !windows_stock
                .iter()
                .any(|family| family.eq_ignore_ascii_case("Inter Variable")),
            "Windows picker should not advertise unbundled Inter Variable when not installed"
        );

        let windows_user_installed = assemble_font_families(
            ["Segoe UI".to_string(), "Inter Variable".to_string()],
            &["Segoe UI", "Microsoft YaHei UI"],
            false,
            "Consolas",
        );
        assert!(
            windows_user_installed
                .iter()
                .any(|family| family == "Inter Variable"),
            "Windows picker should still list Inter Variable if installed in system fonts"
        );

        let non_windows =
            assemble_font_families(["SF Pro".to_string()], &[".SystemUIFont"], true, "Menlo");
        assert!(
            non_windows.iter().any(|family| family == "Inter Variable"),
            "non-Windows platforms should keep bundled Inter Variable in the picker"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn font_family_matching_accepts_fontconfig_aliases_without_substring_matches() {
        assert!(font_family_matches(
            "JetBrains Mono",
            "JetBrains Mono,JetBrains Mono Light"
        ));
        assert!(!font_family_matches("Mono", "JetBrains Mono"));
        assert!(is_bundled_font_family("IBM Plex Sans"));
        assert!(!is_bundled_font_family("JetBrains Mono"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn selected_font_lookup_ignores_missing_and_logical_families() {
        assert!(system_font_paths("Vibex Missing Font 9f2c").is_empty());
        assert!(system_font_paths("monospace").is_empty());
        assert!(system_font_paths("sans-serif").is_empty());

        let patterns = system_font_match_patterns("Example Sans");
        assert!(patterns.iter().any(|p| p == "Example Sans:weight=medium"));
        assert!(patterns.iter().any(|p| p == "Example Sans:weight=semibold"));
        assert!(patterns.iter().any(|p| p == "Example Sans:weight=bold"));

        let selected = system_font_paths("JetBrains Mono");
        assert!(selected.len() <= patterns.len());
        assert!(selected.iter().all(|path| path.is_file()));
    }

    #[test]
    fn storage_bucket_prefers_specific_runtime_artifacts() {
        assert_eq!(storage_bucket("vibex.db-wal"), StorageBucket::Database);
        assert_eq!(
            storage_bucket("acp-agents/agents/codex/node_modules/index.js"),
            StorageBucket::AgentInstallation
        );
        assert_eq!(
            storage_bucket("clipboard-attachments/image.bin"),
            StorageBucket::Attachment
        );
        assert_eq!(
            storage_bucket("terminal-output.log"),
            StorageBucket::Diagnostic
        );
        // The developer FPS HUD's samples are diagnostics, so the usage report
        // counts them and the diagnostics cleanup owns them.
        assert_eq!(
            storage_bucket(&format!(
                "diagnostics/{}",
                crate::performance_log::FPS_MONITOR_LOG_FILE
            )),
            StorageBucket::Diagnostic
        );
        assert_eq!(
            storage_bucket("sessions/transcript.json"),
            StorageBucket::Session
        );
        assert_eq!(storage_bucket("sessions/item.json"), StorageBucket::Session);
        assert_eq!(storage_bucket("misc.bin"), StorageBucket::Other);
    }

    #[test]
    fn storage_usage_total_includes_agent_installations() {
        let usage = StorageUsage {
            agent_installation_bytes: 7,
            ..StorageUsage::default()
        };
        assert_eq!(usage.total_bytes(), 7);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_autostart_contents_escape_exec_path() {
        let content = String::from_utf8(launch_at_login_contents(
            Path::new("/tmp/Vibex \\\"preview\\\"/vibex"),
            "dev.vibex.preview",
        ))
        .unwrap();
        assert!(content.contains("Exec=\"/tmp/Vibex \\\\\\\"preview\\\\\\\"/vibex\""));
    }

    #[test]
    fn macos_autostart_xml_escapes_executable_path() {
        assert_eq!(
            xml_escape("/Applications/Vibex & Preview <1>/vibex"),
            "/Applications/Vibex &amp; Preview &lt;1&gt;/vibex"
        );
    }

    #[test]
    fn windows_autostart_batch_escapes_percent_expansion() {
        assert_eq!(
            windows_batch_escape(r"C:\\Apps\\Vibex %preview%\\vibex.exe"),
            r"C:\\Apps\\Vibex %%preview%%\\vibex.exe"
        );
    }

    fn launch_at_login_tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn write_launch_at_login_file_atomic_creates_overwrites_and_cleans_up_on_rename_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir
            .path()
            .join("autostart")
            .join("dev.vibex.preview.desktop");

        write_launch_at_login_file_atomic(&target, "[Desktop Entry]\nName=Vibex\n")
            .expect("initial atomic launch-at-login write");
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "[Desktop Entry]\nName=Vibex\n"
        );
        assert!(launch_at_login_tmp_entries(target.parent().unwrap()).is_empty());

        write_launch_at_login_file_atomic(&target, "[Desktop Entry]\nName=Vibex Updated\n")
            .expect("atomic launch-at-login overwrite");
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "[Desktop Entry]\nName=Vibex Updated\n"
        );
        assert!(launch_at_login_tmp_entries(target.parent().unwrap()).is_empty());

        let blocking_dir = dir.path().join("blocked.desktop");
        fs::create_dir(&blocking_dir).expect("create blocking directory");
        assert!(
            write_launch_at_login_file_atomic(&blocking_dir, "[Desktop Entry]\n").is_err(),
            "rename over an existing directory must fail"
        );
        assert!(
            launch_at_login_tmp_entries(dir.path()).is_empty(),
            "failed write_launch_at_login_file_atomic must clean up sibling .tmp. files"
        );

        let invalid = write_launch_at_login_file_atomic(Path::new(""), "[Desktop Entry]\n")
            .expect_err("empty launch-at-login path must be rejected");
        assert_eq!(invalid.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by platform tests"]
    fn write_launch_at_login_bare_relative_helper() {
        if env::var_os("VIBEX_PLATFORM_LAUNCH_AT_LOGIN_BARE_RELATIVE").is_none() {
            return;
        }
        let path = Path::new("dev.vibex.preview.desktop");
        assert_eq!(path.parent(), Some(Path::new("")));
        write_launch_at_login_file_atomic(path, "[Desktop Entry]\nName=Vibex\n")
            .expect("bare relative filename must succeed");
    }

    #[test]
    fn write_launch_at_login_file_atomic_supports_bare_relative_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = Command::new(env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "platform::tests::write_launch_at_login_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_PLATFORM_LAUNCH_AT_LOGIN_BARE_RELATIVE", "1")
            .output()
            .expect("run launch-at-login bare relative helper");
        assert!(
            output.status.success(),
            "launch-at-login bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("dev.vibex.preview.desktop")).unwrap(),
            "[Desktop Entry]\nName=Vibex\n"
        );
        assert!(launch_at_login_tmp_entries(dir.path()).is_empty());
    }

    #[test]
    fn windows_default_app_open_command_uses_rundll32_without_cmd_shell() {
        let path = Path::new(r"C:\Users\me\notes & drafts ^ (1) %TEMP%\report.pdf");
        let command = windows_default_app_open_command(path);
        assert_eq!(command.get_program(), std::ffi::OsStr::new("rundll32.exe"));
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                std::ffi::OsStr::new("url.dll,FileProtocolHandler"),
                path.as_os_str(),
            ]
        );
    }

    #[test]
    fn windows_native_terminal_command_uses_current_dir_without_passing_cwd_to_cmd_args() {
        let cwd = Path::new(r"C:\Work\a & b ^ (1) %TEMP%");
        let command = windows_native_terminal_command(cwd);
        assert_eq!(command.get_program(), std::ffi::OsStr::new("cmd"));
        let args = command.get_args().collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                std::ffi::OsStr::new("/C"),
                std::ffi::OsStr::new("start"),
                std::ffi::OsStr::new(""),
                std::ffi::OsStr::new("cmd.exe"),
            ]
        );
        assert_eq!(command.get_current_dir(), Some(cwd));
        assert!(
            !args
                .iter()
                .any(|arg| *arg == cwd.as_os_str() || arg.to_string_lossy().contains('&')),
            "cwd must be passed via current_dir rather than cmd.exe shell args: {args:?}"
        );
    }

    #[test]
    fn open_external_url_rejects_empty_and_control_character_urls() {
        for empty in ["", "   "] {
            let error = open_external_url(empty).expect_err("empty URL must be rejected");
            assert_eq!(error.code, "external_url_empty");
        }
        for bad in [
            "https://example.com\nhttps://evil.example",
            "https://example.com/\rfoo",
            "https://example.com/\0bar",
            "https://example.com/\x1b[31m",
            "https://example.com/\x7f",
        ] {
            let error =
                open_external_url(bad).expect_err("URL with control chars must be rejected");
            assert_eq!(
                error.code, "external_url_invalid",
                "unexpected error code for {bad:?}"
            );
        }
    }

    #[cfg(unix)]
    fn unix_child_is_reaped(pid: u32) -> bool {
        #[cfg(target_os = "linux")]
        {
            match fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => true,
                Ok(stat) => stat
                    .rsplit_once(") ")
                    .and_then(|(_, rest)| rest.split_whitespace().nth(1))
                    .and_then(|ppid| ppid.parse::<u32>().ok())
                    .is_some_and(|ppid| ppid != std::process::id()),
                Err(_) => false,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            true
        }
    }

    #[cfg(unix)]
    #[test]
    fn reap_detached_child_reaps_exited_unix_child_without_leaving_zombie() {
        let child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn quick child");
        let pid = child.id();
        reap_detached_child(child);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut reaped = false;
        while std::time::Instant::now() < deadline {
            if unix_child_is_reaped(pid) {
                reaped = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(reaped, "detached Unix child {pid} remained unreaped");
    }

    #[cfg(target_os = "linux")]
    fn assert_appimage_env_sanitized(command: &Command, context: &str) {
        let envs = command.get_envs().collect::<BTreeMap<_, _>>();
        assert_eq!(
            envs.get(std::ffi::OsStr::new("APPDIR")),
            Some(&None),
            "{context}: APPDIR must be removed"
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("APPIMAGE")),
            Some(&None),
            "{context}: APPIMAGE must be removed"
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(std::ffi::OsStr::new("/usr/lib"))),
            "{context}: mount-local LD_LIBRARY_PATH entry must be stripped"
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("QT_PLUGIN_PATH")),
            Some(&None),
            "{context}: fully mount-local QT_PLUGIN_PATH must be removed"
        );
        assert_eq!(
            envs.get(std::ffi::OsStr::new("XDG_DATA_DIRS")),
            Some(&Some(std::ffi::OsStr::new("/usr/share"))),
            "{context}: mount-local XDG_DATA_DIRS entry must be stripped"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as an isolated subprocess by AppImage sanitization tests"]
    fn platform_appimage_sanitization_test_helper() {
        use std::os::unix::fs::PermissionsExt as _;

        if env::var_os("VIBEX_PLATFORM_APPIMAGE_TEST").is_none() {
            return;
        }

        assert_appimage_env_sanitized(
            &build_fc_match_command("JetBrains Mono"),
            "platform::build_fc_match_command",
        );
        assert_appimage_env_sanitized(&build_fc_list_command(), "platform::build_fc_list_command");
        assert_appimage_env_sanitized(
            &bounded_text::build_fc_match_family_command("JetBrains Mono"),
            "bounded_text::build_fc_match_family_command",
        );
        assert_appimage_env_sanitized(
            &bounded_text::build_fc_match_cjk_command(":lang=zh-cn:weight=regular"),
            "bounded_text::build_fc_match_cjk_command",
        );

        let mut detached = Command::new("xdg-open");
        detached.arg("/opt/example.txt");
        configure_detached_open_command(&mut detached);
        assert_appimage_env_sanitized(&detached, "platform::configure_detached_open_command");

        let wait_file = |path: &Path| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                if let Ok(content) = fs::read_to_string(path) {
                    return content;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for {}",
                    path.display()
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let wait_reaped = |pid: u32| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                if unix_child_is_reaped(pid) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("detached Unix child {pid} remained unreaped");
        };

        let bin_dir = PathBuf::from(
            env::var_os("VIBEX_PLATFORM_FAKE_BIN").expect("VIBEX_PLATFORM_FAKE_BIN env"),
        );
        let work_dir = fs::canonicalize(PathBuf::from(
            env::var_os("VIBEX_PLATFORM_WORK_DIR").expect("VIBEX_PLATFORM_WORK_DIR env"),
        ))
        .expect("canonicalize work dir");
        let sample_file = work_dir.join("note & draft.txt");
        fs::write(&sample_file, "hello").expect("write sample file");

        let report_path = work_dir.join("detached-env.txt");
        let mut live_command = Command::new("/bin/sh");
        live_command
            .args([
                "-c",
                "ORIG_PATH=\"$PATH\"; PATH=/usr/bin:/bin; OUT=\"$1\"; \
                 printf '%s|%s|%s|%s|%s|%s|%s|%s' \
                   \"${APPDIR:-UNSET}\" \
                   \"${LD_LIBRARY_PATH:-UNSET}\" \
                   \"${QT_PLUGIN_PATH:-UNSET}\" \
                   \"${XDG_DATA_DIRS:-UNSET}\" \
                   \"$ORIG_PATH\" \
                   \"$(readlink /proc/$$/fd/0)\" \
                   \"$(readlink /proc/$$/fd/1)\" \
                   \"$(readlink /proc/$$/fd/2)\" \
                   > \"$OUT.tmp\" && mv \"$OUT.tmp\" \"$OUT\"",
                "--",
            ])
            .arg(&report_path);
        spawn_open_command(&mut live_command, "test_open_failed", "test open failed")
            .expect("spawn_open_command should succeed");
        assert_eq!(
            wait_file(&report_path),
            format!(
                "UNSET|/usr/lib|UNSET|/usr/share|{}|/dev/null|/dev/null|/dev/null",
                bin_dir.display()
            )
        );

        let gio_out = work_dir.join("gio-out.txt");
        let gio_pid_file = work_dir.join("gio.pid");
        let gio_script = bin_dir.join("gio");
        fs::write(
            &gio_script,
            format!(
                "#!/bin/sh\n\
                 ORIG_PATH=\"$PATH\"\n\
                 PATH=/usr/bin:/bin\n\
                 printf '%s' \"$$\" > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\n\
                 printf '%s|%s|%s|%s|%s|%s|%s|%s|%s' \
                   \"$1\" \"$2\" \
                   \"${{APPDIR:-UNSET}}\" \
                   \"${{LD_LIBRARY_PATH:-UNSET}}\" \
                   \"${{QT_PLUGIN_PATH:-UNSET}}\" \
                   \"$ORIG_PATH\" \
                   \"$(readlink /proc/$$/fd/0)\" \
                   \"$(readlink /proc/$$/fd/1)\" \
                   \"$(readlink /proc/$$/fd/2)\" \
                   > '{out}.tmp' && mv '{out}.tmp' '{out}'\n",
                pid = gio_pid_file.display(),
                out = gio_out.display(),
            ),
        )
        .expect("write fake gio");
        fs::set_permissions(&gio_script, fs::Permissions::from_mode(0o755))
            .expect("chmod fake gio");

        open_path_with_default_app(&sample_file).expect("open_path_with_default_app via gio");
        assert_eq!(
            wait_file(&gio_out),
            format!(
                "open|{}|UNSET|/usr/lib|UNSET|{}|/dev/null|/dev/null|/dev/null",
                sample_file.display(),
                bin_dir.display()
            )
        );
        wait_reaped(wait_file(&gio_pid_file).parse::<u32>().expect("gio pid"));

        let _ = fs::remove_file(&gio_out);
        let _ = fs::remove_file(&gio_pid_file);

        let test_url = "https://example.com/docs?a=1&b=2";
        open_external_url(test_url).expect("open_external_url via gio");
        assert_eq!(
            wait_file(&gio_out),
            format!(
                "open|{test_url}|UNSET|/usr/lib|UNSET|{}|/dev/null|/dev/null|/dev/null",
                bin_dir.display()
            )
        );
        wait_reaped(wait_file(&gio_pid_file).parse::<u32>().expect("gio pid"));

        let term_out = work_dir.join("term-out.txt");
        let term_pid_file = work_dir.join("term.pid");
        let term_script = bin_dir.join("vibex-fake-term");
        fs::write(
            &term_script,
            format!(
                "#!/bin/sh\n\
                 ORIG_PATH=\"$PATH\"\n\
                 PATH=/usr/bin:/bin\n\
                 printf '%s' \"$$\" > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\n\
                 printf '%s|%s|%s|%s|%s|%s|%s|%s' \
                   \"$(pwd)\" \
                   \"${{APPDIR:-UNSET}}\" \
                   \"${{LD_LIBRARY_PATH:-UNSET}}\" \
                   \"${{QT_PLUGIN_PATH:-UNSET}}\" \
                   \"$ORIG_PATH\" \
                   \"$(readlink /proc/$$/fd/0)\" \
                   \"$(readlink /proc/$$/fd/1)\" \
                   \"$(readlink /proc/$$/fd/2)\" \
                   > '{out}.tmp' && mv '{out}.tmp' '{out}'\n",
                pid = term_pid_file.display(),
                out = term_out.display(),
            ),
        )
        .expect("write fake terminal");
        fs::set_permissions(&term_script, fs::Permissions::from_mode(0o755))
            .expect("chmod fake terminal");

        open_native_terminal_for_path(&sample_file).expect("open_native_terminal_for_path");
        assert_eq!(
            wait_file(&term_out),
            format!(
                "{}|UNSET|/usr/lib|UNSET|{}|/dev/null|/dev/null|/dev/null",
                work_dir.display(),
                bin_dir.display()
            )
        );
        wait_reaped(wait_file(&term_pid_file).parse::<u32>().expect("term pid"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn appimage_sanitization_strips_mount_env_across_platform_and_bounded_text_commands() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("bin");
        let work_dir = dir.path().join("work");
        fs::create_dir_all(&bin_dir).expect("create fake bin dir");
        fs::create_dir_all(&work_dir).expect("create work dir");
        let appimage_path = format!("/opt/vibex-test-mount/usr/bin:{}", bin_dir.display());

        let output = Command::new(env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "platform::tests::platform_appimage_sanitization_test_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_PLATFORM_APPIMAGE_TEST", "1")
            .env("VIBEX_PLATFORM_FAKE_BIN", &bin_dir)
            .env("VIBEX_PLATFORM_WORK_DIR", &work_dir)
            .env("TERMINAL", "vibex-fake-term")
            .env("PATH", &appimage_path)
            .env("APPDIR", "/opt/vibex-test-mount")
            .env("APPIMAGE", "/opt/vibex-test.AppImage")
            .env("LD_LIBRARY_PATH", "/opt/vibex-test-mount/usr/lib:/usr/lib")
            .env("QT_PLUGIN_PATH", "/opt/vibex-test-mount/usr/plugins")
            .env(
                "XDG_DATA_DIRS",
                "/opt/vibex-test-mount/usr/share:/usr/share",
            )
            .output()
            .expect("run AppImage sanitization helper");
        assert!(
            output.status.success(),
            "AppImage sanitization helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_system_font_file_allows_symlinks_and_rejects_oversized_dirs_and_fifos() {
        let dir = tempfile::tempdir().expect("tempdir");

        let font_bytes = b"\x00\x01\x00\x00fake-ttf-font-data";
        let font_path = dir.path().join("sample.ttf");
        fs::write(&font_path, font_bytes).expect("write font");

        // Regular font file reads cleanly.
        assert_eq!(
            read_system_font_file(&font_path).expect("read regular font"),
            font_bytes
        );

        // Exact limit succeeds, limit - 1 fails.
        assert!(read_system_font_file_bounded(&font_path, font_bytes.len()).is_ok());
        assert_eq!(
            read_system_font_file_bounded(&font_path, font_bytes.len() - 1)
                .expect_err("cap - 1 must fail")
                .kind(),
            io::ErrorKind::InvalidData
        );

        // Symlink to regular font file must be accepted (NixOS/Debian/Ubuntu font layouts).
        let link_path = dir.path().join("linked.ttf");
        std::os::unix::fs::symlink(&font_path, &link_path).expect("create font symlink");
        assert_eq!(
            read_system_font_file(&link_path).expect("read symlinked font"),
            font_bytes
        );

        // Oversized (> 128 MiB) font file is rejected without unbounded reads.
        let oversized = dir.path().join("oversized.ttc");
        let file = fs::File::create(&oversized).expect("create oversized");
        file.set_len((MAX_SYSTEM_FONT_FILE_BYTES as u64) + 1)
            .expect("extend oversized font");
        drop(file);
        assert_eq!(
            read_system_font_file(&oversized)
                .expect_err("oversized font must fail")
                .kind(),
            io::ErrorKind::InvalidData
        );

        // Directory is rejected.
        let subdir = dir.path().join("fonts.d");
        fs::create_dir(&subdir).expect("create subdir");
        assert_eq!(
            read_system_font_file(&subdir)
                .expect_err("directory font must fail")
                .kind(),
            io::ErrorKind::InvalidInput
        );

        // FIFO fails immediately without blocking.
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;
        let fifo = dir.path().join("font.fifo");
        let c_path = CString::new(fifo.as_os_str().as_bytes()).expect("cstr fifo");
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert_eq!(
            read_system_font_file(&fifo)
                .expect_err("FIFO font must fail without blocking")
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fontconfig_command_runner_caps_pipes_without_deadlock_and_kills_timed_out_group() {
        // 1. Verbose stdout + stderr (> 64 KiB pipe buffer each) completes without
        // deadlocking and strictly caps captured stdout bytes.
        let mut flood = Command::new("/bin/sh");
        flood.args([
            "-c",
            "dd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'A'; \
             dd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'E' >&2",
        ]);
        let captured =
            run_bounded_fontconfig_command(flood, std::time::Duration::from_secs(5), 4096)
                .expect("flood command should succeed");
        assert_eq!(captured.len(), 4096);
        assert!(captured.iter().all(|&b| b == b'A'));

        // 2. Non-zero exit returns None.
        let mut failing = Command::new("/bin/sh");
        failing.args(["-c", "echo ok; exit 7"]);
        assert!(
            run_bounded_fontconfig_command(failing, std::time::Duration::from_secs(5), 4096)
                .is_none()
        );

        // 3. Timed-out subprocess kills and reaps the entire process group
        // (including spawned grandchild holding pipes open).
        let dir = tempfile::tempdir().expect("tempdir");
        let grandchild_pid_file = dir.path().join("grandchild.pid");
        let mut hang = Command::new("/bin/sh");
        hang.args([
            "-c",
            "sleep 30 & pid=$!; printf '%s' \"$pid\" > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; wait",
            "--",
            &grandchild_pid_file.to_string_lossy(),
        ]);
        let started = std::time::Instant::now();
        let outcome =
            run_bounded_fontconfig_command(hang, std::time::Duration::from_millis(300), 4096);
        assert!(outcome.is_none(), "hanging fontconfig probe must time out");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "timeout must not block waiting on grandchild"
        );

        let raw_pid = fs::read_to_string(&grandchild_pid_file)
            .expect("grandchild pid file should be written before timeout");
        let grandchild_pid = raw_pid
            .trim()
            .parse::<libc::pid_t>()
            .expect("valid grandchild pid");
        assert!(grandchild_pid > 1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut alive = true;
        while std::time::Instant::now() < deadline {
            // SAFETY: signal 0 only probes process existence.
            let rc = unsafe { libc::kill(grandchild_pid, 0) };
            if rc != 0 {
                alive = false;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            !alive,
            "timed-out grandchild {grandchild_pid} must be terminated by SIGKILL to -pgid"
        );
    }
}
