//! Console ownership while the interface is on screen.
//!
//! Entering the alternate screen takes the *screen*, not the *process*. The
//! authority seat boots a `DesktopRuntime` in this process, and components
//! report progress and failures with `eprintln!`: the runtime's startup stages,
//! for instance, finish on background tasks well after the first frame is
//! painted. A byte written like that lands in the middle of a frame, wraps at
//! the last column and can scroll the alternate screen — the residue a
//! character-grid client must never show.
//!
//! So the interface diverts the process's `stderr` into a spill file for as
//! long as it owns the terminal, and hands the terminal's own descriptor back
//! when it leaves. Nothing disappears in silence: [`captured`] reports the
//! spill file, and the client says where the output went once the screen is
//! restored.
//!
//! The diversion is process-wide because `eprintln!` writes to the descriptor
//! itself, not to a handle this crate could wrap. It is also best-effort: when
//! the spill file cannot be created the interface still starts, and the
//! previous behaviour — diagnostics on the terminal — stands.
//!
//! `stdout` is deliberately left alone: it is the renderer's, and diverting it
//! would divert the frames too.

use std::io;
use std::path::PathBuf;

/// Chooses the spill file. Without it the file lives in the user-private
/// `$VIBEX_HOME/tmp/vibex-tui-<pid>.log` (or `~/.vibex/tmp/vibex-tui-<pid>.log`),
/// falling back to `std::env::temp_dir()/vibex-tui-<pid>.log` only when no
/// home directory is available.
pub const LOG_ENVIRONMENT: &str = "VIBEX_TUI_LOG";

/// The spill file for this process, installed once and reused across terminal
/// hand-offs.
///
/// It outlives a single [`divert_stderr`] / [`restore_stderr`] pair because
/// `$EDITOR` releases the guard and re-acquires it: the same file has to keep
/// collecting output instead of being truncated on the way back.
#[cfg(unix)]
static SPILL: std::sync::Mutex<Option<Spill>> = std::sync::Mutex::new(None);

#[cfg(unix)]
struct Spill {
    /// The terminal's own descriptor, kept for the restore.
    terminal: rustix::fd::OwnedFd,
    /// The open spill file; `stderr` is re-pointed at this descriptor.
    file: std::fs::File,
    path: PathBuf,
}

#[cfg(unix)]
fn spill() -> std::sync::MutexGuard<'static, Option<Spill>> {
    // A panic while the interface owns the terminal must not make the restore
    // impossible, so a poisoned lock is recovered rather than unwrapped.
    SPILL.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(unix)]
fn spill_path_from(
    log_env: Option<std::ffi::OsString>,
    vibex_home_env: Option<std::ffi::OsString>,
    default_vibex_home: Option<PathBuf>,
    pid: u32,
) -> (PathBuf, Option<PathBuf>) {
    if let Some(explicit) = log_env.and_then(crate::user_home::non_empty_env_path) {
        return (explicit, None);
    }
    let file_name = format!("vibex-tui-{pid}.log");
    if let Some(dir) = crate::user_home::vibex_tmp_dir_from(vibex_home_env, default_vibex_home) {
        return (dir.join(file_name), Some(dir));
    }
    (std::env::temp_dir().join(file_name), None)
}

#[cfg(unix)]
fn spill_path_and_private_dir() -> (PathBuf, Option<PathBuf>) {
    spill_path_from(
        std::env::var_os(LOG_ENVIRONMENT),
        crate::user_home::vibex_home_env_value(),
        crate::user_home::default_vibex_home(),
        std::process::id(),
    )
}

#[cfg(unix)]
#[allow(dead_code)]
fn spill_path() -> PathBuf {
    spill_path_and_private_dir().0
}

#[cfg(unix)]
fn parse_spill_pid(file_name: &str) -> Option<u32> {
    let middle = file_name.strip_prefix("vibex-tui-")?.strip_suffix(".log")?;
    if middle.is_empty() || !middle.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    middle.parse::<u32>().ok()
}

#[cfg(unix)]
const KILL_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(200);
#[cfg(unix)]
const KILL_PROBE_STDERR_MAX_BYTES: usize = 4096;

#[cfg(any(target_os = "linux", all(unix, test)))]
fn proc_stat_is_dead(stat: &str) -> bool {
    let Some((_, after_comm)) = stat.rsplit_once(") ") else {
        return false;
    };
    matches!(after_comm.split_whitespace().next(), Some("Z" | "X" | "x"))
}

#[cfg(unix)]
fn run_bounded_kill_probe(
    program: &str,
    pid_arg: &str,
    timeout: std::time::Duration,
) -> io::Result<Option<(std::process::ExitStatus, Vec<u8>)>> {
    use std::io::Read as _;

    let mut command = std::process::Command::new(program);
    command
        .args(["-0", pid_arg])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn()?;
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = stderr.take() {
            let _ = (&mut pipe)
                .take(KILL_PROBE_STDERR_MAX_BYTES as u64)
                .read_to_end(&mut bytes);
            let _ = io::copy(&mut pipe, &mut io::sink());
        }
        bytes
    });
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr_bytes = reader.join().unwrap_or_default();
                return Ok(Some((status, stderr_bytes)));
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Ok(None);
            }
        }
    }
}

#[cfg(unix)]
fn pid_is_dead(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    if i32::try_from(pid).is_err() {
        return false;
    }
    #[cfg(target_os = "linux")]
    if std::path::Path::new("/proc").is_dir() {
        let stat_path = format!("/proc/{pid}/stat");
        return match std::fs::read_to_string(&stat_path) {
            Ok(stat) => proc_stat_is_dead(&stat),
            Err(err) if err.kind() == io::ErrorKind::NotFound => true,
            Err(_) => match std::fs::metadata(format!("/proc/{pid}")) {
                Ok(_) => false,
                Err(err) if err.kind() == io::ErrorKind::NotFound => true,
                Err(_) => false,
            },
        };
    }
    let pid_arg = pid.to_string();
    let probe_result = run_bounded_kill_probe("/bin/kill", &pid_arg, KILL_PROBE_TIMEOUT)
        .or_else(|_| run_bounded_kill_probe("kill", &pid_arg, KILL_PROBE_TIMEOUT));
    let Ok(Some((status, stderr))) = probe_result else {
        return false;
    };
    if status.success() {
        return false;
    }
    String::from_utf8_lossy(&stderr)
        .to_ascii_lowercase()
        .contains("no such process")
}

#[cfg(unix)]
fn cleanup_stale_spill_logs(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(pid) = parse_spill_pid(name) else {
            continue;
        };
        if pid_is_dead(pid) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(unix)]
fn open_spill_file(
    path: &std::path::Path,
    private_dir: Option<&std::path::Path>,
) -> io::Result<std::fs::File> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    if let Some(dir) = private_dir {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing non-directory or symlink spill directory",
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                builder.recursive(true).mode(0o700);
                builder.create(dir)?;
            }
            Err(err) => return Err(err),
        }
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        cleanup_stale_spill_logs(dir);
    } else if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(parent)?;
    }

    let existing_meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refusing non-regular spill log path",
                ));
            }
            Some(meta)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };

    let file = if let Some(pre_meta) = existing_meta {
        let opened = std::fs::OpenOptions::new()
            .write(true)
            .mode(0o600)
            .open(path)?;
        let opened_meta = opened.metadata()?;
        if !opened_meta.is_file()
            || opened_meta.dev() != pre_meta.dev()
            || opened_meta.ino() != pre_meta.ino()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing non-regular spill log path",
            ));
        }
        opened.set_len(0)?;
        opened
    } else {
        let opened = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        let opened_meta = opened.metadata()?;
        if !opened_meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing non-regular spill log path",
            ));
        }
        opened
    };
    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    Ok(file)
}

/// Point the process's `stderr` at the spill file, creating it on first use.
///
/// Idempotent: a second call after [`restore_stderr`] re-points `stderr` at the
/// same file rather than starting a new one.
#[cfg(unix)]
pub fn divert_stderr() -> io::Result<()> {
    let mut spill = spill();
    if spill.is_none() {
        let (path, private_dir) = spill_path_and_private_dir();
        let file = open_spill_file(&path, private_dir.as_deref())?;
        let terminal = rustix::io::dup(rustix::stdio::stderr()).map_err(io::Error::from)?;
        *spill = Some(Spill {
            terminal,
            file,
            path,
        });
    }
    let installed = spill.as_ref().expect("the spill was just installed");
    rustix::stdio::dup2_stderr(&installed.file).map_err(io::Error::from)
}

/// Hand `stderr` back to the terminal. Idempotent.
#[cfg(unix)]
pub fn restore_stderr() {
    let spill = spill();
    let Some(installed) = spill.as_ref() else {
        return;
    };
    // Failing here leaves the interface unable to report anything, but there is
    // no second strategy to fall back to, and the caller is on its way out.
    let _ = rustix::stdio::dup2_stderr(&installed.terminal);
}

/// The spill file and its size, once output has been diverted into it.
///
/// `None` means nothing was written to `stderr` while the interface owned the
/// terminal, which is the normal case for a remote seat.
#[cfg(unix)]
pub fn captured() -> Option<(PathBuf, u64)> {
    let spill = spill();
    let installed = spill.as_ref()?;
    let bytes = installed
        .file
        .metadata()
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    (bytes > 0).then(|| (installed.path.clone(), bytes))
}

/// Point the process's `stderr` at the spill file.
///
/// The diversion is a descriptor operation; without one there is nothing to
/// divert and the interface keeps the historical behaviour.
#[cfg(not(unix))]
pub fn divert_stderr() -> io::Result<()> {
    Ok(())
}

/// Hand `stderr` back to the terminal.
#[cfg(not(unix))]
pub fn restore_stderr() {}

/// The spill file and its size, once output has been diverted into it.
///
/// Nothing is diverted without a descriptor layer, so there is never a file.
#[cfg(not(unix))]
pub fn captured() -> Option<(PathBuf, u64)> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn spill_path_resolves_under_vibex_home_tmp_by_default() {
        let home = tempfile::tempdir().expect("temp VIBEX_HOME");
        let _vibex_home = crate::user_home::ScopedTestVibexHome::set(home.path());

        let expected_dir = home.path().join("tmp");
        let expected_path = expected_dir.join(format!("vibex-tui-{}.log", std::process::id()));
        if std::env::var_os(LOG_ENVIRONMENT)
            .and_then(crate::user_home::non_empty_env_path)
            .is_none()
        {
            assert_eq!(spill_path(), expected_path);
            assert_eq!(
                spill_path_and_private_dir(),
                (expected_path.clone(), Some(expected_dir.clone()))
            );
        }

        let (resolved, private_dir) = spill_path_from(
            None,
            Some(home.path().as_os_str().to_os_string()),
            Some(PathBuf::from("/ignored/default")),
            std::process::id(),
        );
        assert_eq!(resolved, expected_path);
        assert_eq!(private_dir, Some(expected_dir));
    }

    #[test]
    fn spill_path_falls_back_from_empty_vibex_home_to_default_and_temp_dir() {
        let default_home = PathBuf::from("/example/home/.vibex");
        let (path, private_dir) = spill_path_from(
            None,
            Some(OsString::from("   ")),
            Some(default_home.clone()),
            4242,
        );
        assert_eq!(path, default_home.join("tmp").join("vibex-tui-4242.log"));
        assert_eq!(private_dir, Some(default_home.join("tmp")));

        let (fallback_path, fallback_private) = spill_path_from(None, None, None, 4242);
        assert_eq!(
            fallback_path,
            std::env::temp_dir().join("vibex-tui-4242.log")
        );
        assert_eq!(fallback_private, None);
    }

    #[test]
    fn spill_path_honors_explicit_log_env_override() {
        let custom = PathBuf::from("/custom/logs/my-tui.log");
        let (path, private_dir) = spill_path_from(
            Some(custom.clone().into_os_string()),
            Some(OsString::from("/ignored/vibex")),
            Some(PathBuf::from("/ignored/default")),
            4242,
        );
        assert_eq!(path, custom);
        assert_eq!(private_dir, None);
    }

    #[test]
    fn open_spill_file_sets_private_permissions_and_cleans_dead_pid_logs() {
        let home = tempfile::tempdir().expect("temp VIBEX_HOME");
        let tmp_dir = home.path().join("tmp");
        std::fs::create_dir_all(&tmp_dir).expect("create tmp dir");
        // Seed looser permissions to verify tightening to 0700.
        std::fs::set_permissions(&tmp_dir, std::fs::Permissions::from_mode(0o755))
            .expect("set initial mode");

        // `i32::MAX` exceeds kernel pid_max on Linux and macOS, so kill(pid, 0)
        // reliably reports ESRCH.
        let dead_log = tmp_dir.join(format!("vibex-tui-{}.log", i32::MAX));
        let live_log = tmp_dir.join(format!("vibex-tui-{}.log", std::process::id()));
        let unrelated = tmp_dir.join("vibex-tui-notes.log");
        std::fs::write(&dead_log, b"stale").expect("write dead log");
        std::fs::write(&live_log, b"live").expect("write live log");
        std::fs::write(&unrelated, b"keep").expect("write unrelated");

        let target = tmp_dir.join("vibex-tui-active.log");
        let _file = open_spill_file(&target, Some(&tmp_dir)).expect("open spill file");

        let dir_mode = std::fs::metadata(&tmp_dir).unwrap().permissions().mode() & 0o777;
        let file_mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "tmp dir must be 0700");
        assert_eq!(file_mode, 0o600, "spill log file must be 0600");
        assert!(!dead_log.exists(), "dead-PID spill log should be removed");
        assert!(live_log.exists(), "live-PID spill log should be preserved");
        assert!(unrelated.exists(), "non-PID log files should be preserved");
    }

    #[test]
    fn open_spill_file_rejects_symlinks_and_non_regular_targets() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("tempdir");
        let victim = dir.path().join("victim.log");
        std::fs::write(&victim, b"preserve-me").expect("seed victim");

        // Symlink to an existing regular file must be rejected without touching victim.
        let link_to_victim = dir.path().join("vibex-tui-symlink.log");
        symlink(&victim, &link_to_victim).expect("create symlink");
        let err = open_spill_file(&link_to_victim, None)
            .expect_err("symlink spill path must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            std::fs::read(&victim).unwrap(),
            b"preserve-me",
            "victim file must not be truncated or modified"
        );

        // Dangling symlink must also be rejected.
        let dangling_target = dir.path().join("does-not-exist.log");
        let dangling_link = dir.path().join("vibex-tui-dangling.log");
        symlink(&dangling_target, &dangling_link).expect("create dangling symlink");
        let err = open_spill_file(&dangling_link, None)
            .expect_err("dangling symlink spill path must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(!dangling_target.exists());

        // Existing directory at spill path must be rejected.
        let subdir = dir.path().join("spill-dir.log");
        std::fs::create_dir(&subdir).expect("create subdir");
        let err =
            open_spill_file(&subdir, None).expect_err("directory spill path must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        // Symlinked private_dir must also be rejected.
        let real_tmp = dir.path().join("real-tmp");
        std::fs::create_dir(&real_tmp).expect("create real tmp");
        let symlink_private = dir.path().join("tmp-link");
        symlink(&real_tmp, &symlink_private).expect("create symlink private dir");
        let err = open_spill_file(
            &symlink_private.join("vibex-tui-1.log"),
            Some(&symlink_private),
        )
        .expect_err("symlink private_dir must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn proc_stat_is_dead_detects_zombie_and_dead_states() {
        // Normal running/sleeping processes are alive.
        assert!(!proc_stat_is_dead("1234 (vibex) S 1 1234 1234 0 -1 0"));
        assert!(!proc_stat_is_dead("1234 (vibex) R 1 1234 1234 0 -1 0"));
        // Process names containing parentheses and spaces must use rsplit_once(") ").
        assert!(!proc_stat_is_dead("42 (weird (Z) name) S 1 42 42 0 -1 0"));
        assert!(proc_stat_is_dead("42 (weird (S) name) Z 1 42 42 0 -1 0"));
        assert!(proc_stat_is_dead("42 (dead-proc) X 1 42 42 0 -1 0"));
        assert!(proc_stat_is_dead("42 (dead-proc) x 1 42 42 0 -1 0"));
        // Malformed lines fail closed (treat as alive so we don't delete logs).
        assert!(!proc_stat_is_dead(""));
        assert!(!proc_stat_is_dead("1234 no-parens Z 1"));
    }

    #[test]
    fn bounded_kill_probe_times_out_promptly_on_wedged_helper() {
        let dir = tempfile::tempdir().expect("tempdir");
        let slow_helper = dir.path().join("slow-kill");
        std::fs::write(&slow_helper, b"#!/bin/sh\nexec sleep 10\n").expect("write helper");
        std::fs::set_permissions(&slow_helper, std::fs::Permissions::from_mode(0o700))
            .expect("chmod helper");

        let start = std::time::Instant::now();
        let result = run_bounded_kill_probe(
            slow_helper.to_str().unwrap(),
            "999999",
            std::time::Duration::from_millis(80),
        )
        .expect("helper should spawn");
        assert!(
            result.is_none(),
            "wedged kill probe must time out and return None"
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "bounded kill probe took too long: {:?}",
            start.elapsed()
        );
    }
}
