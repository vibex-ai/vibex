//! Thin console-subsystem launcher for the Windows multicall `vibex-desktop`
//! binary.
//!
//! On Windows, `vibex-desktop.exe` compiles with `windows_subsystem = "windows"`
//! so GUI launches never flash a console window. A GUI-subsystem executable
//! cannot keep a shell waiting or attach to an interactive terminal on its own,
//! so Windows packages stage this small console-subsystem proxy as `vibex.exe`
//! beside `vibex-desktop.exe`. The proxy forwards all arguments to
//! `vibex-desktop.exe --vibex-cli ...`, waits for completion, and exits with
//! the child status, eliminating a duplicate static copy of the runtime.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Leading flag that instructs `vibex-desktop` to dispatch directly into the
/// shared CLI/TUI entry point without initializing the GUI shell.
pub const MULTICALL_CLI_FLAG: &str = "--vibex-cli";

/// Sibling desktop executable name on the active platform.
#[cfg(windows)]
pub const DESKTOP_BINARY_NAME: &str = "vibex-desktop.exe";
/// Sibling desktop executable name on non-Windows platforms (used by tests).
#[cfg(not(windows))]
pub const DESKTOP_BINARY_NAME: &str = "vibex-desktop";

/// Resolves the sibling `vibex-desktop` executable next to `proxy_exe`.
pub fn resolve_sibling_desktop_binary(proxy_exe: &Path) -> Result<PathBuf, String> {
    let Some(directory) = proxy_exe.parent().filter(|dir| !dir.as_os_str().is_empty()) else {
        return Err(format!(
            "cannot resolve install directory from launcher path `{}`",
            proxy_exe.display()
        ));
    };
    Ok(directory.join(DESKTOP_BINARY_NAME))
}

/// Builds the argument vector passed to `vibex-desktop`, prepending
/// [`MULTICALL_CLI_FLAG`] while preserving raw `OsString` arguments losslessly.
pub fn build_forwarded_args<I, S>(raw_args: I) -> Vec<OsString>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut forwarded = vec![OsString::from(MULTICALL_CLI_FLAG)];
    forwarded.extend(raw_args.into_iter().map(|arg| arg.as_ref().to_os_string()));
    forwarded
}

/// Installs a process-local Windows console control handler that absorbs
/// `Ctrl+C` and `Ctrl+Break` in the proxy wrapper while letting the child
/// process handle them normally.
///
/// A callback function (rather than `SetConsoleCtrlHandler(None, 1)`) is used
/// deliberately because a `NULL` handler sets the inheritable `IGNORE_CTRL_C`
/// flag, which would strip `Ctrl+C` delivery from the child CLI/TUI.
#[cfg(windows)]
fn install_proxy_ctrl_handler() {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };

    unsafe extern "system" fn handle_console_ctrl(ctrl_type: u32) -> i32 {
        i32::from(ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT)
    }

    // SAFETY: `handle_console_ctrl` matches `PHANDLER_ROUTINE` and performs no
    // heap allocation or blocking calls.
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(handle_console_ctrl), 1);
    }
}

#[cfg(not(windows))]
fn install_proxy_ctrl_handler() {}

/// Spawns `desktop_exe` with `--vibex-cli` and `raw_args`, inheriting stdio
/// handles, and returns the child process exit code.
pub fn forward_to_desktop<I, S>(desktop_exe: &Path, raw_args: I) -> Result<i32, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if !desktop_exe.is_file() {
        return Err(format!(
            "missing sibling desktop executable `{}`",
            desktop_exe.display()
        ));
    }
    install_proxy_ctrl_handler();
    let status = Command::new(desktop_exe)
        .args(build_forwarded_args(raw_args))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| format!("failed to launch `{}`: {error}", desktop_exe.display()))?;
    Ok(status.code().unwrap_or(1))
}

/// Executes the launcher from the current process path and arguments, returning
/// the numeric exit code to pass to `std::process::exit`.
pub fn run_from_env() -> i32 {
    let current_exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            eprintln!("vibex: could not determine launcher path: {error}");
            return 1;
        }
    };
    let desktop_exe = match resolve_sibling_desktop_binary(&current_exe) {
        Ok(path) => path,
        Err(message) => {
            eprintln!("vibex: {message}");
            return 1;
        }
    };
    match forward_to_desktop(&desktop_exe, std::env::args_os().skip(1)) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("vibex: {message}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sibling_desktop_binary_in_same_directory() {
        let proxy = Path::new("/opt/vibex/vibex.exe");
        let resolved = resolve_sibling_desktop_binary(proxy).unwrap();
        assert_eq!(resolved, Path::new("/opt/vibex").join(DESKTOP_BINARY_NAME));
    }

    #[test]
    fn rejects_launcher_path_without_parent_directory() {
        let error = resolve_sibling_desktop_binary(Path::new("vibex.exe")).unwrap_err();
        assert!(error.contains("cannot resolve install directory"));
    }

    #[test]
    fn prepends_multicall_flag_and_preserves_arguments_in_order() {
        let forwarded = build_forwarded_args(["status", "--channel", "stable", "--home", "C:\\x"]);
        assert_eq!(
            forwarded,
            vec![
                OsString::from("--vibex-cli"),
                OsString::from("status"),
                OsString::from("--channel"),
                OsString::from("stable"),
                OsString::from("--home"),
                OsString::from("C:\\x"),
            ]
        );
    }

    #[test]
    fn empty_arguments_still_forward_multicall_flag() {
        let forwarded = build_forwarded_args(std::iter::empty::<&str>());
        assert_eq!(forwarded, vec![OsString::from("--vibex-cli")]);
    }

    #[test]
    fn missing_sibling_binary_fails_with_clear_error() {
        let missing = Path::new("/nonexistent/vibex-dir/vibex-desktop.exe");
        let error = forward_to_desktop(missing, ["--version"]).unwrap_err();
        assert!(error.contains("missing sibling desktop executable"));
    }
}
