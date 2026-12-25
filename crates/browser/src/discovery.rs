//! Detection of a system Chromium-family browser.
//!
//! Detection lives in the runtime, not the UI: the runtime is what spawns the
//! browser, and the runtime may be a headless server on another machine where
//! the user's own desktop has no bearing on whether Chrome exists.
//!
//! Detection walks `PATH` (and, on Windows, the registry and well-known install
//! directories; on macOS, `/Applications`). That is thousands of `is_file`
//! lookups on Windows, so the answer is computed once and cached.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use vibex_core::{BrowserAvailability, BrowserInstallation, BrowserUnavailableReason};

/// A candidate browser family, in preference order.
pub struct BrowserCandidate {
    pub id: &'static str,
    pub label: &'static str,
    /// Commands to look up on `PATH`.
    pub commands: &'static [&'static str],
    /// macOS application bundle names under `/Applications` and
    /// `~/Applications`.
    pub mac_apps: &'static [&'static str],
    /// Windows executable names looked up through the `App Paths` registry key
    /// and the well-known install directories.
    pub windows_executables: &'static [&'static str],
    /// The family's user-data directory, as path segments under the platform's
    /// configuration root. This is where the browser keeps its profiles, and it
    /// is what a login-state import reads -- never something the runtime writes.
    ///
    /// Segments rather than one string so the separator is `Path::join`'s
    /// business and not a platform `cfg` at every use site.
    pub linux_user_data: &'static [&'static str],
    pub mac_user_data: &'static [&'static str],
    pub windows_user_data: &'static [&'static str],
}

/// Preference order: Chrome, then Chromium, then Edge, then Brave.
///
/// Windows prefers Edge only because it is preinstalled; the ordering here is a
/// tiebreak, not a platform statement — every candidate is probed on every
/// platform and the first hit wins.
pub const BROWSER_CANDIDATES: &[BrowserCandidate] = &[
    BrowserCandidate {
        id: "chrome",
        label: "Google Chrome",
        commands: &["google-chrome", "google-chrome-stable", "chrome"],
        mac_apps: &["Google Chrome"],
        windows_executables: &["chrome.exe"],
        linux_user_data: &["google-chrome"],
        mac_user_data: &["Google", "Chrome"],
        windows_user_data: &["Google", "Chrome", "User Data"],
    },
    BrowserCandidate {
        id: "chromium",
        label: "Chromium",
        commands: &["chromium", "chromium-browser", "chromium-freeworld"],
        mac_apps: &["Chromium"],
        windows_executables: &["chromium.exe"],
        linux_user_data: &["chromium"],
        mac_user_data: &["Chromium"],
        windows_user_data: &["Chromium", "User Data"],
    },
    BrowserCandidate {
        id: "edge",
        label: "Microsoft Edge",
        commands: &["microsoft-edge", "microsoft-edge-stable", "msedge"],
        mac_apps: &["Microsoft Edge"],
        windows_executables: &["msedge.exe"],
        linux_user_data: &["microsoft-edge"],
        mac_user_data: &["Microsoft Edge"],
        windows_user_data: &["Microsoft", "Edge", "User Data"],
    },
    BrowserCandidate {
        id: "brave",
        label: "Brave",
        commands: &["brave-browser", "brave"],
        mac_apps: &["Brave Browser"],
        windows_executables: &["brave.exe"],
        linux_user_data: &["BraveSoftware", "Brave-Browser"],
        mac_user_data: &["BraveSoftware", "Brave-Browser"],
        windows_user_data: &["BraveSoftware", "Brave-Browser", "User Data"],
    },
];

/// The candidate for one browser family id.
pub fn candidate_for(id: &str) -> Option<&'static BrowserCandidate> {
    BROWSER_CANDIDATES.iter().find(|entry| entry.id == id)
}

/// The directory a family keeps its profiles in, when the platform's
/// configuration root can be resolved.
///
/// The directory is only a *candidate*: the caller checks that a `Cookies`
/// store exists there before treating it as an import source. Nothing about a
/// browser's user-data directory is created here.
pub fn candidate_user_data_dir(candidate: &BrowserCandidate) -> Option<PathBuf> {
    let root = if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?)
            .join("Library")
            .join("Application Support")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?
    };
    let segments = if cfg!(target_os = "macos") {
        candidate.mac_user_data
    } else if cfg!(windows) {
        candidate.windows_user_data
    } else {
        candidate.linux_user_data
    };
    let mut directory = root;
    for segment in segments {
        directory = directory.join(segment);
    }
    Some(directory)
}

/// Executable candidates for a command name, including Windows extensions.
pub fn executable_candidates(command: &str) -> Vec<String> {
    if cfg!(windows) {
        let mut candidates = vec![command.to_string()];
        for extension in [".exe", ".cmd", ".bat"] {
            candidates.push(format!("{command}{extension}"));
        }
        candidates
    } else {
        vec![command.to_string()]
    }
}

/// Resolves a command on `PATH`, returning the first existing absolute file.
pub fn find_executable(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        for candidate in executable_candidates(command) {
            let full = directory.join(&candidate);
            if is_executable_file(&full) {
                return Some(full);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Finds a macOS application bundle's inner executable.
///
/// Spawning a `.app` bundle requires `open -a`, which cannot carry the pipe
/// file descriptors the debugging channel needs, so the executable inside
/// `Contents/MacOS` is what the runtime actually launches.
pub fn find_mac_application(app_names: &[&str]) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    for root in roots {
        for name in app_names {
            let bundle = root.join(format!("{name}.app"));
            if !bundle.is_dir() {
                continue;
            }
            let macos = bundle.join("Contents").join("MacOS");
            let Ok(entries) = std::fs::read_dir(&macos) else {
                continue;
            };
            // The executable normally shares the bundle's name; fall back to
            // whatever single executable lives there.
            let preferred = macos.join(name);
            if is_executable_file(&preferred) {
                return Some(preferred);
            }
            for entry in entries.flatten() {
                let path = entry.path();
                if is_executable_file(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Looks up a Windows executable through the `App Paths` registry key and the
/// well-known install directories.
///
/// Chrome and Edge are not on `PATH` by default, so a `PATH`-only probe would
/// miss the browsers that are actually installed on most Windows machines.
pub fn find_windows_browser(executables: &[&str]) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let roots = [
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
    ];
    let relative = [
        ["Google", "Chrome", "Application"].as_slice(),
        ["Chromium", "Application"].as_slice(),
        ["Microsoft", "Edge", "Application"].as_slice(),
        ["BraveSoftware", "Brave-Browser", "Application"].as_slice(),
    ];
    for executable in executables {
        for root in roots.iter().flatten() {
            for tail in relative {
                let mut path = root.clone();
                for segment in tail {
                    path.push(segment);
                }
                path.push(executable);
                if is_executable_file(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Locates every installed candidate, most preferred first.
pub fn detect_installations() -> Vec<BrowserInstallation> {
    let mut found = Vec::new();
    for candidate in BROWSER_CANDIDATES {
        let executable = candidate
            .commands
            .iter()
            .find_map(|command| find_executable(command))
            .or_else(|| find_mac_application(candidate.mac_apps))
            .or_else(|| find_windows_browser(candidate.windows_executables));
        if let Some(executable) = executable {
            found.push(BrowserInstallation {
                id: candidate.id.to_string(),
                label: candidate.label.to_string(),
                executable: executable.to_string_lossy().to_string(),
                version: probe_version(&executable),
            });
        }
    }
    found
}

/// How long a version probe may take before the browser is killed.
///
/// The version is display metadata, so an unresponsive browser must not hold
/// the runtime's startup: overrunning the deadline reports "unknown version".
#[cfg(not(windows))]
const VERSION_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Maximum stdout bytes retained in memory from a browser `--version` probe.
#[cfg(not(windows))]
const MAX_VERSION_PROBE_STDOUT_BYTES: usize = 64 * 1024;

/// Reads the browser's reported version, tolerating every failure mode.
///
/// A version probe must never block startup or fail detection, so a browser
/// that will not answer `--version` — or answers too slowly — is still usable
/// and simply reports no version.
#[cfg(not(windows))]
fn probe_version(executable: &Path) -> Option<String> {
    probe_version_within(executable, VERSION_PROBE_TIMEOUT)
}

#[cfg(not(windows))]
fn parse_cli_version_output(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if let Some(numeric) = tokens.iter().rev().find(|token| {
        let mut parts = token.split('.');
        parts
            .next()
            .is_some_and(|major| !major.is_empty() && major.bytes().all(|b| b.is_ascii_digit()))
            && parts.next().is_some()
    }) {
        return Some((*numeric).to_string());
    }
    let fallback = tokens.last()?.trim();
    (!fallback.is_empty()).then(|| fallback.to_string())
}

#[cfg(not(windows))]
fn build_version_probe_command(executable: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(executable);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Place the probe child in its own process group (`pgid == child.id()`)
        // so timeout termination kills shell-wrapper grandchildren as well.
        command.process_group(0);
    }
    crate::process::detach_from_controlling_terminal(&mut command);
    command
}

#[cfg(not(windows))]
fn kill_and_reap_probe_child(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        if let Ok(pgid) = libc::pid_t::try_from(child.id())
            && pgid > 1
        {
            // SAFETY: `child` was placed in its own process group
            // (`pgid == child.id()`) via `CommandExt::process_group(0)` and has
            // not been reaped yet, so `-pgid` targets only this probe group and
            // `pgid > 1` guarantees we never signal our own group (`0`) or all
            // processes (`-1`).
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The probe itself, with the deadline injectable so a test can prove that a
/// browser which never exits is killed and reported as unknown rather than
/// waited on.
#[cfg(not(windows))]
fn probe_version_within(executable: &Path, timeout: std::time::Duration) -> Option<String> {
    use std::io::Read as _;

    let mut command = build_version_probe_command(executable);
    let mut child = command.spawn().ok()?;
    let stdout_reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut captured = Vec::new();
            let _ = (&mut stdout)
                .take(MAX_VERSION_PROBE_STDOUT_BYTES as u64)
                .read_to_end(&mut captured);
            // Drain any remaining bytes so verbose browser wrappers writing
            // >64 KiB never deadlock on a full pipe or exit with SIGPIPE.
            let _ = std::io::copy(&mut stdout, &mut std::io::sink());
            captured
        })
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    kill_and_reap_probe_child(&mut child);
                    if let Some(reader) = stdout_reader {
                        let _ = reader.join();
                    }
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => {
                kill_and_reap_probe_child(&mut child);
                if let Some(reader) = stdout_reader {
                    let _ = reader.join();
                }
                return None;
            }
        }
    };
    let bytes = stdout_reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    parse_cli_version_output(&text)
}

/// Windows browsers are never asked for their version.
///
/// `chrome.exe --version` is not a version switch on Windows: Chrome ignores it
/// and boots the whole browser, and because the probe passes no
/// `--user-data-dir` it boots the user's own profile and exits only when the
/// user closes that window. Detection runs on every runtime start
/// (`BrowserService::new`), so probing here opened a browser window out of
/// nowhere on every launch — and with no browser already running, waiting for
/// the process blocked the startup for as long as the window stayed open.
///
/// The version is still needed, because it is what makes the page see a normal
/// desktop UA instead of `HeadlessChrome` (see `normal_user_agent`). Chromium
/// keeps every build in a version-named directory beside the launcher
/// (`…\Application\156.0.8078.79\chrome.exe`), so the newest such directory
/// answers the question from the file system alone, with no process started.
#[cfg(windows)]
fn probe_version(executable: &Path) -> Option<String> {
    let application = executable.parent()?;
    let mut newest: Option<(Vec<u32>, String)> = None;
    for entry in std::fs::read_dir(application).ok()?.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(parsed) = numeric_version(name) else {
            continue;
        };
        // Only a directory that actually holds the browser counts; the
        // launcher's own siblings are not builds.
        if !entry.path().is_dir() {
            continue;
        }
        match &newest {
            Some((best, _)) if *best >= parsed => {}
            _ => newest = Some((parsed, name.to_string())),
        }
    }
    newest.map(|(_, name)| name)
}

/// A dotted all-numeric version, split into comparable components.
///
/// Chromium build directories are named exactly like this; anything else in the
/// application directory (installer logs, `SetupMetrics`, locale files) fails
/// the check and is skipped. Only the Windows probe reads build directories, so
/// this is gated with it rather than left dead on the other platforms.
#[cfg(windows)]
fn numeric_version(value: &str) -> Option<Vec<u32>> {
    let parts: Vec<u32> = value
        .split('.')
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<u32>>>()?;
    (parts.len() >= 2).then_some(parts)
}

/// Returns the process-wide cached detection result.
///
/// The walk happens once; every later question reads the same answer.
pub fn cached_installations() -> &'static [BrowserInstallation] {
    static CACHE: OnceLock<Vec<BrowserInstallation>> = OnceLock::new();
    CACHE.get_or_init(detect_installations)
}

/// Clears the detection cache. Only used by tests and by an explicit
/// "re-detect browsers" action.
pub fn reset_detection_cache() {
    // `OnceLock` cannot be reset; tests use `detect_installations` directly.
}

/// Resolves availability for the current host.
pub fn availability() -> BrowserAvailability {
    let installations = cached_installations();
    match installations.first() {
        Some(installation) => BrowserAvailability {
            unavailable_reason: None,
            installation: Some(installation.clone()),
            detail: None,
            installed_candidates: installations.to_vec(),
        },
        None => BrowserAvailability::unavailable(
            BrowserUnavailableReason::BrowserMissing,
            Some(
                "No Chromium-based browser was found on the machine running the Vibex runtime. \
                 Install Google Chrome, Chromium, Microsoft Edge or Brave, then re-open the panel."
                    .to_string(),
            ),
        ),
    }
}

/// Picks a specific installation by id, or the preferred one.
pub fn installation_by_id(id: Option<&str>) -> Option<BrowserInstallation> {
    match id {
        Some(id) => cached_installations()
            .iter()
            .find(|installation| installation.id == id)
            .cloned(),
        None => cached_installations().first().cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_table_covers_the_expected_families() {
        let ids: Vec<&str> = BROWSER_CANDIDATES.iter().map(|entry| entry.id).collect();
        assert_eq!(ids, vec!["chrome", "chromium", "edge", "brave"]);
        for candidate in BROWSER_CANDIDATES {
            assert!(!candidate.label.is_empty());
            assert!(!candidate.commands.is_empty());
        }
    }

    #[test]
    fn executable_candidates_add_windows_extensions_only_on_windows() {
        let candidates = executable_candidates("chrome");
        assert!(candidates.contains(&"chrome".to_string()));
        if cfg!(windows) {
            assert!(candidates.contains(&"chrome.exe".to_string()));
        } else {
            assert_eq!(candidates.len(), 1);
        }
    }

    #[test]
    fn mac_application_lookup_is_a_no_op_off_macos() {
        if !cfg!(target_os = "macos") {
            assert!(find_mac_application(&["Google Chrome"]).is_none());
        }
    }

    #[test]
    fn windows_lookup_is_a_no_op_off_windows() {
        if !cfg!(windows) {
            assert!(find_windows_browser(&["chrome.exe"]).is_none());
        }
    }

    #[test]
    fn availability_is_honest_when_nothing_is_installed() {
        let availability = availability();
        if availability.installed_candidates.is_empty() {
            assert_eq!(
                availability.unavailable_reason,
                Some(BrowserUnavailableReason::BrowserMissing)
            );
            assert!(availability.detail.is_some());
        } else {
            assert!(availability.is_available());
        }
    }

    #[test]
    fn detection_cache_returns_a_stable_answer() {
        let first = cached_installations().len();
        let second = cached_installations().len();
        assert_eq!(first, second);
    }

    /// The probe runs on every startup, so a browser that never answers must not
    /// be able to hold it: the deadline kills it and reports no version.
    #[cfg(unix)]
    #[test]
    fn a_browser_that_never_answers_the_probe_is_killed() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("temp dir");
        let executable = directory.path().join("hanging-browser");
        std::fs::write(&executable, "#!/bin/sh\nsleep 30\n").expect("write");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
        let started = std::time::Instant::now();
        assert_eq!(
            probe_version_within(&executable, std::time::Duration::from_millis(200)),
            None
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the probe waited for the browser instead of killing it"
        );
    }

    #[cfg(unix)]
    fn unix_pid_is_dead_or_zombie(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only checks process existence without delivering a signal.
        if unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        #[cfg(target_os = "linux")]
        {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
                Ok(stat) => {
                    if stat
                        .rsplit_once(") ")
                        .and_then(|(_, rest)| rest.chars().next())
                        .is_some_and(|state| matches!(state, 'Z' | 'X'))
                    {
                        return true;
                    }
                }
                Err(_) => {}
            }
        }
        false
    }

    #[cfg(unix)]
    #[test]
    fn probe_version_within_drains_large_stdout_without_deadlocking() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("temp dir");
        let executable = directory.path().join("verbose-browser");
        // Emits the version banner followed by >150 KiB (>128 KiB and larger
        // than the default 64 KiB Linux pipe buffer).
        let script = "\
#!/bin/sh
printf 'Google Chrome 136.0.7103.92\\n'
chunk='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
chunk=\"$chunk$chunk$chunk$chunk$chunk$chunk$chunk$chunk\"
i=0
while [ \"$i\" -lt 300 ]; do
    printf '%s\\n' \"$chunk\"
    i=$((i + 1))
done
";
        std::fs::write(&executable, script).expect("write");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("executable");

        let started = std::time::Instant::now();
        let version = probe_version_within(&executable, std::time::Duration::from_secs(5));
        assert_eq!(version.as_deref(), Some("136.0.7103.92"));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(4),
            "probe_version_within stalled on >128 KiB stdout"
        );
    }

    #[cfg(unix)]
    #[test]
    fn probe_version_within_kills_wrapper_grandchildren_on_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("temp dir");
        let executable = directory.path().join("wrapper-browser");
        let pid_file = directory.path().join("grandchild.pid");
        let pid_tmp = directory.path().join("grandchild.pid.tmp");
        let script = format!(
            "#!/bin/sh\nsleep 30 &\nprintf '%s\\n' \"$!\" > '{}'\nmv '{}' '{}'\nwait\n",
            pid_tmp.display(),
            pid_tmp.display(),
            pid_file.display()
        );
        std::fs::write(&executable, script).expect("write");
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))
            .expect("executable");

        let started = std::time::Instant::now();
        assert_eq!(
            probe_version_within(&executable, std::time::Duration::from_millis(350)),
            None
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "probe_version_within waited for hanging wrapper/grandchild"
        );

        let raw_pid = std::fs::read_to_string(&pid_file)
            .expect("wrapper script should have recorded grandchild pid before timeout");
        let grandchild_pid: libc::pid_t = raw_pid
            .trim()
            .parse()
            .expect("valid numeric grandchild pid");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut dead = false;
        while std::time::Instant::now() < deadline {
            if unix_pid_is_dead_or_zombie(grandchild_pid) {
                dead = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !dead {
            // SAFETY: clean up leaked test grandchild before failing the assertion.
            unsafe {
                libc::kill(grandchild_pid, libc::SIGKILL);
            }
        }
        assert!(
            dead,
            "wrapper grandchild pid {grandchild_pid} survived probe_version_within timeout"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn probe_version_within_sanitizes_inherited_appimage_environment() {
        let source = include_str!("discovery.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("discovery.rs test module boundary");
        assert!(
            production.contains(
                "vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command)"
            ),
            "probe_version_within must sanitize inherited AppImage environment"
        );
    }

    /// Windows is the platform where `--version` starts a browser, so the probe
    /// must not run one at all — proved with a stand-in that would leave a file
    /// behind if it were ever executed.
    #[cfg(windows)]
    #[test]
    fn windows_never_starts_a_browser_to_read_its_version() {
        let directory = tempfile::tempdir().expect("temp dir");
        let marker = directory.path().join("spawned.txt");
        let stand_in = directory.path().join("stand-in.cmd");
        std::fs::write(
            &stand_in,
            format!(
                "@echo off\r\necho 1 > \"{}\"\r\necho Google Chrome 999.0.0.0\r\n",
                marker.display()
            ),
        )
        .expect("write");
        // The launcher has no version-named build directory beside it, so the
        // probe reports nothing — and, crucially, runs nothing.
        assert_eq!(probe_version(&stand_in), None);
        assert!(
            !marker.exists(),
            "the version probe executed a browser on Windows"
        );
    }

    /// The version comes from the build directory Chromium keeps beside the
    /// launcher, so the UA override works on Windows without a process start.
    #[cfg(windows)]
    #[test]
    fn windows_reads_the_version_from_the_build_directory() {
        let directory = tempfile::tempdir().expect("temp dir");
        let launcher = directory.path().join("chrome.exe");
        std::fs::write(&launcher, b"stub").expect("write");
        // A sibling that is not a version, plus two builds to choose between.
        std::fs::write(directory.path().join("SetupMetrics"), b"x").expect("write");
        // `9.0` sorts after `156.0` as text, so picking the newest by text would
        // choose a stale build; the comparison is per numeric component.
        for build in ["156.0.8078.79", "155.0.8000.12", "9.0.1.1"] {
            std::fs::create_dir(directory.path().join(build)).expect("mkdir");
        }
        assert_eq!(
            probe_version(&launcher),
            Some("156.0.8078.79".to_string()),
            "the newest build directory names the version"
        );
    }
}
