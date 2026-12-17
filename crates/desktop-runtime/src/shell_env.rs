//! Cross-platform host shell `PATH` capture for GUI and headless launches.
//!
//! When a desktop application is launched from Finder, Spotlight, a desktop
//! launcher, or a Windows shortcut, its inherited `PATH` often omits toolchains
//! configured in shell profiles (Homebrew, nvm, fnm, Volta, mise, uv, Cargo,
//! Scoop, pnpm, or vendor-managed CLI directories). Capturing the user's login
//! shell `PATH` once at startup lets Vibex discover user-installed Agent CLIs
//! without requiring manual command overrides.

use std::collections::HashSet;
use std::env;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
const SHELL_PATH_MARKER_START: &str = "__VIBEX_PATH_START__";
#[cfg(unix)]
const SHELL_PATH_MARKER_END: &str = "__VIBEX_PATH_END__";
#[cfg(unix)]
const SHELL_CAPTURE_TIMEOUT: Duration = Duration::from_secs(4);

/// Captures host executable search directories and registers them with
/// `vibex_config_switch::set_host_shell_search_paths`.
pub fn capture_and_register_host_shell_search_paths(headless: bool) -> Vec<PathBuf> {
    let paths = capture_host_shell_search_paths(headless);
    vibex_config_switch::set_host_shell_search_paths(paths.clone());
    paths
}

/// Triggers a one-time background login-shell `PATH` capture so GUI launches
/// discover user-installed Agent CLIs without blocking startup.
pub fn ensure_host_shell_search_paths_captured_async(headless: bool) {
    static CAPTURED: std::sync::Once = std::sync::Once::new();
    CAPTURED.call_once(|| {
        if cfg!(test) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("vibex-shell-path-probe".to_string())
            .spawn(move || {
                let _ = capture_and_register_host_shell_search_paths(headless);
            });
    });
}

/// Captures host executable search directories without mutating process state.
pub fn capture_host_shell_search_paths(headless: bool) -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        capture_unix_shell_search_paths(headless)
    }
    #[cfg(windows)]
    {
        let _ = headless;
        capture_windows_search_paths()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = headless;
        Vec::new()
    }
}

#[cfg(unix)]
fn capture_unix_shell_search_paths(headless: bool) -> Vec<PathBuf> {
    let shell = env::var("SHELL")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && Path::new(value).is_file())
        .unwrap_or_else(|| "/bin/sh".to_string());

    let mut collected = Vec::new();
    let mut seen = HashSet::new();

    // Always try a non-interactive login shell first: it never blocks on
    // interactive prompt frameworks or TTY reads.
    if let Some(raw_path) = run_shell_path_probe(&shell, &["-l", "-c"]) {
        extend_unique_unix_paths(&mut collected, &mut seen, &raw_path);
    }

    // In desktop GUI mode, some shells only populate nvm/fnm/volta/brew in
    // interactive rc files (`.zshrc` / `.bashrc`). Run an interactive login
    // probe with stdin detached and a strict timeout when not running headless.
    let skip_interactive = headless
        || env::var("VIBEX_HEADLESS")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if !skip_interactive
        && is_interactive_shell_candidate(&shell)
        && let Some(raw_path) = run_shell_path_probe(&shell, &["-i", "-l", "-c"])
    {
        extend_unique_unix_paths(&mut collected, &mut seen, &raw_path);
    }

    collected
}

#[cfg(unix)]
fn is_interactive_shell_candidate(shell: &str) -> bool {
    let name = Path::new(shell)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    matches!(name, "zsh" | "bash" | "fish" | "ksh" | "mksh")
}

#[cfg(unix)]
fn run_shell_path_probe(shell: &str, flags: &[&str]) -> Option<String> {
    let is_fish = Path::new(shell)
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name == "fish");
    let script = if is_fish {
        format!(
            "printf '{SHELL_PATH_MARKER_START}%s{SHELL_PATH_MARKER_END}' (string join ':' $PATH)"
        )
    } else {
        format!("printf '{SHELL_PATH_MARKER_START}%s{SHELL_PATH_MARKER_END}' \"$PATH\"")
    };

    let mut command = Command::new(shell);
    command
        .args(flags)
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("TERM", "dumb");

    // Strip AppImage variables so the login shell does not inherit AppImage
    // loader overrides when launched from a Linux AppImage bundle.
    for key in ["APPDIR", "APPIMAGE", "OWD", "LD_LIBRARY_PATH"] {
        if env::var_os("APPIMAGE").is_some() {
            command.env_remove(key);
        }
    }

    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + SHELL_CAPTURE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }

    let output = child.wait_with_output().ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    extract_marked_path(&stdout)
}

#[cfg(unix)]
fn extract_marked_path(stdout: &str) -> Option<String> {
    let start = stdout.find(SHELL_PATH_MARKER_START)? + SHELL_PATH_MARKER_START.len();
    let remainder = &stdout[start..];
    let end = remainder.find(SHELL_PATH_MARKER_END)?;
    let raw = remainder[..end].trim();
    (!raw.is_empty()).then(|| raw.to_string())
}

#[cfg(unix)]
fn extend_unique_unix_paths(
    collected: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
    raw_path: &str,
) {
    let appdir = env::var_os("APPDIR").map(PathBuf::from);
    for dir in env::split_paths(raw_path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if let Some(appdir_root) = appdir.as_ref()
            && dir.starts_with(appdir_root)
        {
            continue;
        }
        if seen.insert(dir.clone()) {
            collected.push(dir);
        }
    }
}

#[cfg(windows)]
fn capture_windows_search_paths() -> Vec<PathBuf> {
    let mut collected = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |dir: PathBuf| {
        if dir.as_os_str().is_empty() {
            return;
        }
        let key = dir.to_string_lossy().to_ascii_lowercase();
        if seen.insert(key) {
            collected.push(dir);
        }
    };

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            push(dir);
        }
    }
    if let Some(appdata) = env::var_os("APPDATA").map(PathBuf::from) {
        push(appdata.join("npm"));
        push(appdata.join("pnpm"));
    }
    if let Some(local_appdata) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        push(local_appdata.join("pnpm"));
        push(local_appdata.join("Volta").join("bin"));
    }
    if let Some(home) = dirs::home_dir() {
        push(home.join(".cargo").join("bin"));
        push(home.join("scoop").join("shims"));
        push(home.join(".local").join("bin"));
        push(home.join(".claude").join("local"));
        push(home.join(".opencode").join("bin"));
        push(home.join(".gemini").join("antigravity-cli").join("bin"));
    }
    if let Some(program_files) = env::var_os("ProgramFiles").map(PathBuf::from) {
        push(program_files.join("Git").join("cmd"));
        push(program_files.join("Git").join("usr").join("bin"));
    }
    collected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn extract_marked_path_ignores_shell_banner_noise() {
        let noisy = "Welcome to zsh!\n__VIBEX_PATH_START__/opt/homebrew/bin:/usr/local/bin__VIBEX_PATH_END__\nbye\n";
        assert_eq!(
            extract_marked_path(noisy).as_deref(),
            Some("/opt/homebrew/bin:/usr/local/bin")
        );
        assert_eq!(extract_marked_path("no markers here"), None);
    }

    #[cfg(unix)]
    #[test]
    fn extend_unique_unix_paths_deduplicates_preserving_order() {
        let mut collected = Vec::new();
        let mut seen = HashSet::new();
        extend_unique_unix_paths(
            &mut collected,
            &mut seen,
            "/opt/homebrew/bin:/usr/local/bin:/opt/homebrew/bin:",
        );
        assert_eq!(
            collected,
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
            ]
        );
    }
}
