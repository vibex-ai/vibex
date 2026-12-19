//! Environment hygiene for child processes spawned by a packaged desktop app.
//!
//! A Linux AppImage is a mount: its launcher exports `APPDIR`, `APPIMAGE` and a
//! `PATH`/`LD_LIBRARY_PATH` that point inside `/tmp/.mount_*`, and every child
//! process inherits them. That is correct for the application's own libraries
//! and wrong for everything it launches: a host binary that loads the bundle's
//! `libglib`/`libdbus` gets a mixed GLib stack and fails with symbol errors
//! before it ever reaches the session bus. The accessibility bridge of the
//! desktop driver fails exactly this way.
//!
//! The policy therefore lives here, once, rather than in each spawner: strip
//! mount-local entries from path lists, drop the launcher markers, and leave
//! every host entry in its original order. Callers apply it to whichever
//! command type they build.

#[cfg(target_os = "linux")]
use std::ffi::{OsStr, OsString};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::process::Command;

/// Path-list variables an AppImage launcher rewrites for its own bundle.
#[cfg(target_os = "linux")]
pub const APPIMAGE_PATH_LIST_KEYS: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "GSETTINGS_SCHEMA_DIR",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
    "PERLLIB",
    "PYTHONHOME",
    "PYTHONPATH",
    "QT_PLUGIN_PATH",
    "XDG_DATA_DIRS",
];

/// Variables only the launcher itself understands.
#[cfg(target_os = "linux")]
pub const APPIMAGE_LAUNCHER_KEYS: &[&str] = &[
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "PYTHONDONTWRITEBYTECODE",
];

/// Removes every entry that lives inside `app_dir` from one path-list value.
///
/// `None` means nothing was mount-local and the inherited value must stay
/// untouched. `Some("")` means every entry was mount-local, which callers
/// translate into removing the variable rather than exporting an empty path
/// list.
#[cfg(target_os = "linux")]
pub fn retain_host_paths(value: &OsStr, app_dir: &Path) -> Option<OsString> {
    let paths = std::env::split_paths(value).collect::<Vec<_>>();
    let retained = paths
        .iter()
        .filter(|path| !path.starts_with(app_dir))
        .cloned()
        .collect::<Vec<_>>();
    if retained.len() == paths.len() {
        return None;
    }
    match std::env::join_paths(retained) {
        Ok(value) if !value.is_empty() => Some(value),
        _ => Some(OsString::new()),
    }
}

/// Applies the AppImage policy to one command.
///
/// The AppImage mount is read from the launched process's `APPDIR`, so this is
/// the entry point for every spawn site that has no reason to see the policy
/// itself. It is a no-op outside Linux and outside an AppImage launch.
pub fn sanitize_inherited_appimage_environment(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::path::PathBuf;

        let Some(app_dir) = std::env::var_os("APPDIR").map(PathBuf::from) else {
            return;
        };
        if !app_dir.is_absolute() {
            return;
        }
        sanitize_appimage_environment(command, &app_dir, |key| std::env::var_os(key));
    }

    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// The policy with the mount and the inherited environment made explicit.
///
/// Taking both as parameters is what lets the tests describe a mount that does
/// not exist on the machine running them, and what keeps the process
/// environment out of the decision.
#[cfg(target_os = "linux")]
pub fn sanitize_appimage_environment(
    command: &mut Command,
    app_dir: &Path,
    inherited_value: impl Fn(&str) -> Option<OsString>,
) {
    for key in APPIMAGE_PATH_LIST_KEYS {
        let Some(value) = inherited_value(key) else {
            continue;
        };
        let Some(retained) = retain_host_paths(&value, app_dir) else {
            continue;
        };
        if retained.is_empty() {
            command.env_remove(key);
        } else {
            command.env(key, retained);
        }
    }

    for key in APPIMAGE_LAUNCHER_KEYS {
        command.env_remove(key);
    }
}

/// Win32 `CREATE_NO_WINDOW` process creation flag (`0x0800_0000`).
///
/// GUI-subsystem binaries on Windows allocate a standalone black console window
/// whenever they spawn a console-subsystem child unless `CREATE_NO_WINDOW` is
/// passed. Keep this constant shared so standard `Command` and `command-group`
/// builders stay aligned.
pub const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Suppress standalone Windows console windows for a background child command.
/// No-op on non-Windows targets.
pub fn apply_windows_no_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        command.creation_flags(WINDOWS_CREATE_NO_WINDOW);
    }

    #[cfg(not(windows))]
    let _ = command;
}

/// Signal requested via `PR_SET_PDEATHSIG` for managed background children on
/// Linux and Android when the parent process exits unexpectedly (`SIGKILL`,
/// OOM, or crash).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const LINUX_PARENT_DEATH_SIGNAL: libc::c_int = libc::SIGTERM;

/// Ask the Linux/Android kernel to deliver [`LINUX_PARENT_DEATH_SIGNAL`] to the
/// child if the thread that forked it exits, and close the fork-to-`prctl` race
/// window with an immediate `getppid()` check.
///
/// On Linux/Android this **must** be paired with
/// [`spawn_on_parent_death_signal_thread`] (or called via
/// [`spawn_std_command_with_parent_death_signal`]) so `fork()` runs on the
/// process-lifetime spawner thread rather than a short-lived worker thread.
///
/// No-op on non-Linux/Android targets (including Windows, macOS, and WASM).
pub fn attach_parent_death_signal(command: &mut Command) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::process::CommandExt as _;

        // SAFETY: `getpid` is always safe to call.
        let parent_pid = unsafe { libc::getpid() };
        let signal = LINUX_PARENT_DEATH_SIGNAL;

        // SAFETY: the hook only performs async-signal-safe syscalls between
        // fork and exec (`prctl`, `getppid`, `_exit`). It does not allocate,
        // lock, or access shared Rust state.
        unsafe {
            command.pre_exec(move || {
                // Best-effort under restrictive seccomp filters: if `prctl`
                // fails we still check whether the parent already exited during
                // the fork window without aborting normal process startup.
                let _ = libc::prctl(
                    libc::PR_SET_PDEATHSIG,
                    signal as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                );
                if libc::getppid() != parent_pid {
                    libc::_exit(128 + signal);
                }
                Ok(())
            });
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let _ = command;
}

#[cfg(any(target_os = "linux", target_os = "android"))]
type SpawnerJob = Box<dyn FnOnce() + Send + 'static>;

/// Process-wide immortal OS thread used to fork background children with
/// `PR_SET_PDEATHSIG` on Linux and Android.
///
/// Linux delivers `PR_SET_PDEATHSIG` when the *thread* that called `fork()`
/// exits, not when the parent process exits. Funneling `spawn()` through a
/// single process-lifetime thread ensures short-lived Tokio `spawn_blocking` or
/// worker threads exiting never trigger spurious `SIGTERM` delivery while the
/// parent process is still alive.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn pdeathsig_spawner_sender() -> Option<&'static std::sync::mpsc::Sender<SpawnerJob>> {
    use std::sync::{OnceLock, mpsc};

    static SPAWNER_TX: OnceLock<Option<mpsc::Sender<SpawnerJob>>> = OnceLock::new();
    SPAWNER_TX
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<SpawnerJob>();
            let spawned = std::thread::Builder::new()
                .name("vibex-pdeathsig-spawner".to_string())
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        job();
                    }
                });
            match spawned {
                Ok(_) => Some(tx),
                Err(_) => None,
            }
        })
        .as_ref()
}

/// Run a child-process spawn closure on the process-lifetime `PR_SET_PDEATHSIG`
/// spawner thread on Linux/Android, or inline on all other platforms.
///
/// Async callers spawning a `tokio::process::Command` or
/// `command_group::AsyncCommandGroup` should capture
/// `tokio::runtime::Handle::try_current().ok()` on the caller thread and enter
/// it inside `spawn` so Tokio registers the child with the caller's reactor.
pub fn spawn_on_parent_death_signal_thread<R, F>(spawn: F) -> R
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let Some(tx) = pdeathsig_spawner_sender() else {
            return spawn();
        };
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        let job: SpawnerJob = Box::new(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(spawn));
            let _ = reply_tx.send(outcome);
        });
        if let Err(std::sync::mpsc::SendError(job)) = tx.send(job) {
            job();
        }
        match reply_rx.recv() {
            Ok(Ok(value)) => value,
            Ok(Err(payload)) => std::panic::resume_unwind(payload),
            Err(_) => panic!("PR_SET_PDEATHSIG spawner thread exited unexpectedly"),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        spawn()
    }
}

/// Spawn a blocking [`Command`] with Linux/Android `PR_SET_PDEATHSIG(SIGTERM)`
/// fallback on the process-lifetime spawner thread.
///
/// On non-Linux/Android targets (including Windows and macOS), calls
/// `command.spawn()` directly on the caller thread and preserves any Windows
/// `creation_flags` (such as [`WINDOWS_CREATE_NO_WINDOW`]) already set on
/// `command`.
pub fn spawn_std_command_with_parent_death_signal(
    mut command: Command,
) -> std::io::Result<std::process::Child> {
    spawn_on_parent_death_signal_thread(move || {
        attach_parent_death_signal(&mut command);
        command.spawn()
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn overrides(command: &Command) -> BTreeMap<OsString, Option<OsString>> {
        command
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(std::ffi::OsStr::to_os_string)))
            .collect()
    }

    #[test]
    fn mount_paths_are_removed_and_host_paths_keep_their_order() {
        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let inherited = BTreeMap::from([
            (
                "PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/bin:/home/test/.local/bin:/usr/bin"),
            ),
            (
                "LD_LIBRARY_PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/lib:/opt/host/lib"),
            ),
            ("PYTHONHOME", OsString::from("/tmp/.mount_vibex-test/usr")),
            (
                "PYTHONPATH",
                OsString::from("/tmp/.mount_vibex-test/usr/share/pyshared"),
            ),
            (
                "XDG_DATA_DIRS",
                OsString::from("/tmp/.mount_vibex-test/usr/share:/usr/local/share:/usr/share"),
            ),
            ("VIBEX_TEST_SENTINEL", OsString::from("preserved")),
        ]);
        let mut command = Command::new("/bin/sh");

        sanitize_appimage_environment(&mut command, app_dir, |key| inherited.get(key).cloned());

        let overrides = overrides(&command);
        assert_eq!(
            overrides.get(OsStr::new("PATH")),
            Some(&Some(OsString::from("/home/test/.local/bin:/usr/bin")))
        );
        assert_eq!(
            overrides.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsString::from("/opt/host/lib")))
        );
        assert_eq!(
            overrides.get(OsStr::new("XDG_DATA_DIRS")),
            Some(&Some(OsString::from("/usr/local/share:/usr/share")))
        );
        for key in [
            "APPDIR",
            "APPIMAGE",
            "ARGV0",
            "OWD",
            "PYTHONDONTWRITEBYTECODE",
            "PYTHONHOME",
            "PYTHONPATH",
        ] {
            assert_eq!(overrides.get(OsStr::new(key)), Some(&None), "{key}");
        }
        assert!(!overrides.contains_key(OsStr::new("VIBEX_TEST_SENTINEL")));
    }

    /// An AppImage mount that covers a whole path list removes the variable
    /// instead of exporting an empty list, which the loader reads as the
    /// current directory.
    #[test]
    fn a_fully_mount_local_path_list_is_removed() {
        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let inherited = BTreeMap::from([(
            "LD_LIBRARY_PATH",
            OsString::from("/tmp/.mount_vibex-test/usr/lib:/tmp/.mount_vibex-test/lib64"),
        )]);
        let mut command = Command::new("/bin/sh");

        sanitize_appimage_environment(&mut command, app_dir, |key| inherited.get(key).cloned());

        assert_eq!(
            overrides(&command).get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&None)
        );
    }

    /// A host value with no mount entry is not rewritten: an untouched
    /// environment must stay untouched.
    #[test]
    fn a_host_only_path_list_is_not_rewritten() {
        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let inherited = BTreeMap::from([(
            "LD_LIBRARY_PATH",
            OsString::from("/opt/host/lib:/usr/local/lib"),
        )]);
        let mut command = Command::new("/bin/sh");

        sanitize_appimage_environment(&mut command, app_dir, |key| inherited.get(key).cloned());

        assert!(!overrides(&command).contains_key(OsStr::new("LD_LIBRARY_PATH")));
    }

    /// The sanitized command can still start a host interpreter — the case the
    /// ACP child hit when the bundle's `PYTHONHOME` reached it.
    #[test]
    fn sanitized_command_imports_host_python_encodings() {
        let app_dir = Path::new("/tmp/.mount_vibex-test");
        let inherited = BTreeMap::from([
            (
                "PATH",
                OsString::from("/tmp/.mount_vibex-test/usr/bin:/usr/bin:/bin"),
            ),
            ("PYTHONHOME", OsString::from("/tmp/.mount_vibex-test/usr")),
            (
                "PYTHONPATH",
                OsString::from("/tmp/.mount_vibex-test/usr/share/pyshared"),
            ),
        ]);
        let mut command = Command::new("python3");
        command.args(["-c", "import encodings"]);
        command.env("PATH", inherited.get("PATH").unwrap());
        command.env("PYTHONHOME", inherited.get("PYTHONHOME").unwrap());
        command.env("PYTHONPATH", inherited.get("PYTHONPATH").unwrap());

        sanitize_appimage_environment(&mut command, app_dir, |key| inherited.get(key).cloned());

        let output = command.output().expect("host python should start");
        assert!(
            output.status.success(),
            "host Python failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore = "invoked as a child process by core PR_SET_PDEATHSIG tests"]
    fn core_pdeathsig_test_helper() {
        let Ok(role) = std::env::var("VIBEX_CORE_PDEATHSIG_TEST_ROLE") else {
            return;
        };
        match role.as_str() {
            "wait_for_stdin_eof" => {
                println!("\nREADY=1");
                let _ = std::io::Write::flush(&mut std::io::stdout());
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
            }
            "middleman_parent" => {
                let mut grandchild_cmd = Command::new(std::env::current_exe().unwrap());
                grandchild_cmd
                    .arg("--exact")
                    .arg("process_environment::tests::core_pdeathsig_test_helper")
                    .arg("--ignored")
                    .arg("--nocapture")
                    .arg("--test-threads=1")
                    .env("VIBEX_CORE_PDEATHSIG_TEST_ROLE", "sleep_until_killed")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let mut grandchild =
                    spawn_std_command_with_parent_death_signal(grandchild_cmd).unwrap();
                println!("\nGRANDCHILD_PID={}", grandchild.id());
                let _ = std::io::Write::flush(&mut std::io::stdout());
                std::thread::sleep(std::time::Duration::from_secs(30));
                let _ = grandchild.wait();
            }
            "sleep_until_killed" => {
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            other => panic!("unexpected VIBEX_CORE_PDEATHSIG_TEST_ROLE: {other}"),
        }
    }

    fn helper_command(role: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--exact")
            .arg("process_environment::tests::core_pdeathsig_test_helper")
            .arg("--ignored")
            .arg("--nocapture")
            .arg("--test-threads=1")
            .env("VIBEX_CORE_PDEATHSIG_TEST_ROLE", role)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        cmd
    }

    fn read_prefixed_value(buf_reader: &mut impl std::io::BufRead, prefix: &str) -> String {
        let mut line = String::new();
        loop {
            line.clear();
            let read = buf_reader.read_line(&mut line).unwrap();
            assert!(
                read > 0,
                "helper stdout ended before emitting `{prefix}` line"
            );
            if let Some(value) = line.trim().strip_prefix(prefix) {
                return value.to_string();
            }
        }
    }

    fn linux_pid_is_gone_or_zombie(pid: libc::pid_t) -> bool {
        // SAFETY: signal 0 only checks process existence without delivering a signal.
        if unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
            Ok(stat) => stat
                .rsplit_once(") ")
                .and_then(|(_, rest)| rest.chars().next())
                .is_some_and(|state| matches!(state, 'Z' | 'X')),
            Err(_) => false,
        }
    }

    #[test]
    fn core_spawn_sets_pdeathsig_and_survives_caller_thread_exit() {
        let mut child = std::thread::spawn(|| {
            spawn_std_command_with_parent_death_signal(helper_command("wait_for_stdin_eof"))
                .unwrap()
        })
        .join()
        .unwrap();

        let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        assert_eq!(read_prefixed_value(&mut stdout, "READY="), "1");

        std::thread::sleep(std::time::Duration::from_millis(120));
        assert!(
            child.try_wait().unwrap().is_none(),
            "child exited prematurely after short-lived caller thread exited"
        );
        drop(child.stdin.take());
        let status = child.wait().unwrap();
        drop(stdout);
        assert!(status.success(), "child exited with {status:?}");
    }

    #[test]
    fn core_spawn_child_exits_when_parent_process_is_sigkilled() {
        let mut middleman = helper_command("middleman_parent")
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut middleman_stdout = std::io::BufReader::new(middleman.stdout.take().unwrap());
        let grandchild_pid: libc::pid_t =
            read_prefixed_value(&mut middleman_stdout, "GRANDCHILD_PID=")
                .parse()
                .unwrap();

        assert!(
            !linux_pid_is_gone_or_zombie(grandchild_pid),
            "grandchild {grandchild_pid} should be running before parent SIGKILL"
        );

        middleman.kill().unwrap();
        let _ = middleman.wait();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut exited = false;
        while std::time::Instant::now() < deadline {
            if linux_pid_is_gone_or_zombie(grandchild_pid) {
                exited = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        if !exited {
            // SAFETY: terminating our own test grandchild on timeout.
            unsafe {
                libc::kill(grandchild_pid, libc::SIGKILL);
            }
        }
        assert!(
            exited,
            "grandchild {grandchild_pid} survived SIGKILL of its parent process"
        );
    }
}

#[cfg(test)]
mod cross_platform_tests {
    use super::*;

    #[test]
    fn windows_create_no_window_constant_and_helper_stay_wired() {
        assert_eq!(WINDOWS_CREATE_NO_WINDOW, 0x0800_0000);
        let source = include_str!("process_environment.rs");
        assert!(source.contains("command.creation_flags(WINDOWS_CREATE_NO_WINDOW);"));
    }
}
