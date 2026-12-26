//! Private, alternates-backed staging repositories.
//!
//! In `all` mode the extra refs a snapshot needs (one per stash, per root
//! index, per root `HEAD`) are written only into
//! `<staging root>/vibex-snapshot-<snapshotId>.git`, whose
//! `objects/info/alternates` points at the source object store. The bundle
//! is created from that repository, which is then deleted, so the source's
//! `refs/` are never mutated and a later `git push --all` can never publish
//! a stale snapshot ref.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use vibex_core::VibexResult;

use crate::fsutil::{io_error, read_regular_file_nofollow_bounded, remove_tree};
use crate::git::{Git, ObjectFormat};

pub const STAGING_REPO_PREFIX: &str = "vibex-snapshot-";
pub const STAGING_REPO_SUFFIX: &str = ".git";
const STAGING_OWNER_PID_FILE: &str = "vibex-owner.pid";
const MAX_STAGING_OWNER_PID_BYTES: u64 = 4096;
#[cfg(any(unix, windows))]
const PID_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(any(unix, windows))]
const MAX_PID_PROBE_OUTPUT_BYTES: usize = 64 * 1024;

pub(crate) struct StagingRepo {
    path: PathBuf,
}

impl StagingRepo {
    pub(crate) fn create(
        staging_root: &Path,
        snapshot_id: &str,
        source_objects: &Path,
        object_format: ObjectFormat,
    ) -> VibexResult<Self> {
        fs::create_dir_all(staging_root)
            .map_err(|error| io_error("snapshot_staging_failed", staging_root, &error))?;
        let path = staging_root.join(format!(
            "{STAGING_REPO_PREFIX}{snapshot_id}{STAGING_REPO_SUFFIX}"
        ));
        let _ = remove_tree(&path);
        let repo = Self { path };
        // Record the live owning PID before initializing the bare repo so a
        // concurrent sweep with `Duration::ZERO` never deletes an in-flight
        // staging repository.
        create_private_dir(&repo.path)?;
        let owner_pid = repo.path.join(STAGING_OWNER_PID_FILE);
        write_private_new_file(&owner_pid, format!("{}\n", std::process::id()).as_bytes())?;
        // The alternates only resolve when both stores use one object format.
        let mut init: Vec<std::ffi::OsString> = vec!["init".into(), "--bare".into(), "-q".into()];
        if let Some(flag) = object_format.init_flag() {
            init.push(flag.into());
        }
        init.push(repo.path.clone().into_os_string());
        Git::new(staging_root, "snapshot_staging_failed").run("init_staging", &init)?;
        let info = repo.path.join("objects").join("info");
        fs::create_dir_all(&info)
            .map_err(|error| io_error("snapshot_staging_failed", &info, &error))?;
        let alternates = info.join("alternates");
        let source = source_objects.to_string_lossy().replace('\\', "/");
        write_private_new_file(&alternates, format!("{source}\n").as_bytes())?;
        Ok(repo)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn objects_dir(&self) -> PathBuf {
        self.path.join("objects")
    }

    pub(crate) fn git(&self) -> Git {
        Git::new(&self.path, "snapshot_git_failed")
    }
}

impl Drop for StagingRepo {
    fn drop(&mut self) {
        let _ = remove_tree(&self.path);
    }
}

fn create_private_dir(path: &Path) -> VibexResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
            .create(path)
            .map_err(|error| io_error("snapshot_staging_failed", path, &error))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|error| io_error("snapshot_staging_failed", path, &error))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path).map_err(|error| io_error("snapshot_staging_failed", path, &error))?;
    }
    Ok(())
}

fn write_private_new_file(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    use std::io::Write as _;

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| io_error("snapshot_staging_failed", path, &error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
            drop(file);
            let _ = fs::remove_file(path);
            return Err(io_error("snapshot_staging_failed", path, &error));
        }
    }
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(io_error("snapshot_staging_failed", path, &error));
    }
    Ok(())
}

/// Deletes leftover staging repositories (from a crash) under
/// `staging_root` whose modification time is at least `min_age` old. Runtimes
/// call this on start with `Duration::ZERO`. Returns how many were removed.
pub fn sweep_stale_staging_repos(staging_root: &Path, min_age: Duration) -> usize {
    let Ok(entries) = fs::read_dir(staging_root) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(STAGING_REPO_PREFIX) || !name.ends_with(STAGING_REPO_SUFFIX) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        if !is_stale(metadata.modified().ok(), now, min_age) {
            continue;
        }
        if staging_repo_has_live_owner(&entry.path()) {
            continue;
        }
        if remove_tree(&entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn staging_repo_has_live_owner(repo_path: &Path) -> bool {
    let Ok(bytes) = read_regular_file_nofollow_bounded(
        &repo_path.join(STAGING_OWNER_PID_FILE),
        MAX_STAGING_OWNER_PID_BYTES,
    ) else {
        return false;
    };
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        return false;
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return false;
    };
    owner_pid_is_alive(pid)
}

fn owner_pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        if Path::new("/proc").is_dir() {
            return match fs::metadata(format!("/proc/{pid}")) {
                Ok(_) => match fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Ok(stat) => !stat
                        .rsplit_once(") ")
                        .and_then(|(_, rest)| rest.chars().next())
                        .is_some_and(|state| matches!(state, 'Z' | 'X')),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                    Err(_) => true,
                },
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
                Err(_) => true,
            };
        }
        unix_kill_zero_is_alive(pid)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        unix_kill_zero_is_alive(pid)
    }
    #[cfg(windows)]
    {
        windows_pid_is_alive(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

#[cfg(any(unix, windows))]
fn run_bounded_pid_probe(
    mut cmd: std::process::Command,
    capture_stderr: bool,
    timeout: Duration,
) -> std::io::Result<Option<(std::process::ExitStatus, Vec<u8>)>> {
    cmd.stdin(std::process::Stdio::null());
    if capture_stderr {
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
    } else {
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
    }
    let mut child = cmd.spawn()?;
    let reader = if capture_stderr {
        child.stderr.take().map(|pipe| {
            std::thread::spawn(move || {
                crate::git::read_bounded_and_drain(pipe, MAX_PID_PROBE_OUTPUT_BYTES).0
            })
        })
    } else {
        child.stdout.take().map(|pipe| {
            std::thread::spawn(move || {
                crate::git::read_bounded_and_drain(pipe, MAX_PID_PROBE_OUTPUT_BYTES).0
            })
        })
    };
    let status = match crate::git::wait_child_with_timeout(&mut child, timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            if let Some(reader) = reader {
                let _ = reader.join();
            }
            return Ok(None);
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(reader) = reader {
                let _ = reader.join();
            }
            return Err(err);
        }
    };
    let output = reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    Ok(Some((status, output)))
}

#[cfg(unix)]
fn unix_kill_zero_is_alive(pid: u32) -> bool {
    if i32::try_from(pid).is_err() {
        return false;
    }
    let pid_arg = pid.to_string();
    let probe = |program: &str| {
        let mut cmd = std::process::Command::new(program);
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
        cmd.args(["-0", &pid_arg]).env("LC_ALL", "C");
        run_bounded_pid_probe(cmd, true, PID_PROBE_TIMEOUT)
    };
    let probe_result = match probe("/bin/kill") {
        Ok(result) => Ok(result),
        Err(_) => probe("kill"),
    };
    let Ok(Some((status, stderr))) = probe_result else {
        return true;
    };
    if status.success() {
        return true;
    }
    !String::from_utf8_lossy(&stderr)
        .to_ascii_lowercase()
        .contains("no such process")
}

#[cfg(windows)]
fn windows_pid_is_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt as _;

    // Windows process IDs fit in signed 32-bit integers, and `tasklist /FI "PID eq <pid>"`
    // rejects values above `i32::MAX` (such as `u32::MAX`) with a non-zero exit status.
    if i32::try_from(pid).is_err() {
        return false;
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let filter = format!("PID eq {pid}");
    let mut cmd = std::process::Command::new("tasklist");
    cmd.args(["/FI", &filter, "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW);
    let Ok(Some((status, stdout))) = run_bounded_pid_probe(cmd, false, PID_PROBE_TIMEOUT) else {
        return true;
    };
    if !status.success() {
        return true;
    }
    let needle = format!(",\"{pid}\",");
    String::from_utf8_lossy(&stdout).contains(&needle)
}

/// Whether a staging repository last modified at `modified` is at least
/// `min_age` old. A modification time after `now` (a pack that started after
/// the sweep read the clock, or clock skew) is never stale; an unknown one is
/// stale only for an unconditional (`min_age == 0`) sweep.
fn is_stale(modified: Option<SystemTime>, now: SystemTime, min_age: Duration) -> bool {
    match modified {
        Some(modified) => now.duration_since(modified).is_ok_and(|age| age >= min_age),
        None => min_age.is_zero(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn future_modification_times_are_never_stale() {
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        assert!(!is_stale(
            Some(now + Duration::from_secs(5)),
            now,
            Duration::ZERO
        ));
        assert!(!is_stale(Some(now + hour), now, hour));
        assert!(is_stale(Some(now), now, Duration::ZERO));
        assert!(is_stale(Some(now - hour), now, hour));
        assert!(!is_stale(Some(now - Duration::from_secs(5)), now, hour));
        assert!(is_stale(None, now, Duration::ZERO));
        assert!(!is_stale(None, now, hour));
    }

    #[test]
    fn owner_pid_liveness_distinguishes_self_zero_and_exited_process() {
        assert!(!owner_pid_is_alive(0));
        assert!(owner_pid_is_alive(std::process::id()));
        assert!(!owner_pid_is_alive(u32::MAX));
    }

    #[test]
    fn sweep_skips_active_staging_repo_owned_by_live_pid_and_cleans_dead_or_legacy_ones() {
        let temp = tempfile::tempdir().unwrap();
        let source_objects = temp.path().join("source-objects");
        fs::create_dir_all(&source_objects).unwrap();

        let active =
            StagingRepo::create(temp.path(), "live-1", &source_objects, ObjectFormat::Sha1)
                .expect("create staging repo");
        let active_path = active.path().to_path_buf();
        assert_eq!(
            fs::read_to_string(active_path.join(STAGING_OWNER_PID_FILE))
                .unwrap()
                .trim(),
            std::process::id().to_string()
        );

        let dead_owner_repo = temp.path().join(format!(
            "{STAGING_REPO_PREFIX}dead-owner{STAGING_REPO_SUFFIX}"
        ));
        fs::create_dir_all(&dead_owner_repo).unwrap();
        fs::write(
            dead_owner_repo.join(STAGING_OWNER_PID_FILE),
            format!("{}\n", u32::MAX),
        )
        .unwrap();

        let legacy_repo = temp
            .path()
            .join(format!("{STAGING_REPO_PREFIX}legacy{STAGING_REPO_SUFFIX}"));
        fs::create_dir_all(&legacy_repo).unwrap();

        assert_eq!(sweep_stale_staging_repos(temp.path(), Duration::ZERO), 2);
        assert!(
            active_path.exists(),
            "sweep must never delete an active staging repo owned by a live process"
        );
        assert!(!dead_owner_repo.exists());
        assert!(!legacy_repo.exists());

        drop(active);
        assert!(!active_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn staging_repo_enforces_0700_dir_and_0600_create_new_metadata_files() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let temp = tempfile::tempdir().unwrap();
        let source_objects = temp.path().join("source-objects");
        fs::create_dir_all(&source_objects).unwrap();

        let staging =
            StagingRepo::create(temp.path(), "priv-1", &source_objects, ObjectFormat::Sha1)
                .expect("create private staging repo");

        let dir_mode = fs::metadata(staging.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "staging repo directory must be 0700");

        let owner_pid = staging.path().join(STAGING_OWNER_PID_FILE);
        let owner_mode = fs::metadata(&owner_pid).unwrap().permissions().mode() & 0o777;
        assert_eq!(owner_mode, 0o600, "vibex-owner.pid must be 0600");

        let alternates = staging
            .path()
            .join("objects")
            .join("info")
            .join("alternates");
        let alternates_mode = fs::metadata(&alternates).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            alternates_mode, 0o600,
            "objects/info/alternates must be 0600"
        );

        // `write_private_new_file` must refuse to overwrite an existing file or follow a symlink.
        let victim = temp.path().join("victim.txt");
        fs::write(&victim, "untouched").unwrap();
        let link = temp.path().join("symlink-target");
        symlink(&victim, &link).unwrap();
        let err = write_private_new_file(&link, b"overwritten")
            .expect_err("create_new(true) must reject existing symlinks");
        assert_eq!(err.code, "snapshot_staging_failed");
        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");
    }

    #[cfg(unix)]
    #[test]
    fn unix_pid_probe_sanitizes_env_caps_output_and_times_out() {
        assert!(unix_kill_zero_is_alive(std::process::id()));
        assert!(!unix_kill_zero_is_alive(u32::MAX));

        // Spawn a short-lived process and reap it so we probe a valid dead PID.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead_pid = child.id();
        let _ = child.wait().unwrap();
        assert!(!unix_kill_zero_is_alive(dead_pid));

        // Verify timeout kills hung probe subprocess and returns Ok(None).
        let mut hang_cmd = std::process::Command::new("sleep");
        hang_cmd.arg("30");
        let start = std::time::Instant::now();
        let timed_out = run_bounded_pid_probe(hang_cmd, true, Duration::from_millis(100))
            .expect("probe spawn should succeed");
        assert!(timed_out.is_none());
        assert!(start.elapsed() < Duration::from_secs(5));

        // Verify oversized stderr output is capped at 64 KiB and drained cleanly.
        let mut noisy_cmd = std::process::Command::new("sh");
        noisy_cmd.args([
            "-c",
            "dd if=/dev/zero bs=4096 count=64 2>/dev/null | tr '\\0' 'P' >&2",
        ]);
        let (status, captured) = run_bounded_pid_probe(noisy_cmd, true, Duration::from_secs(10))
            .expect("noisy probe should succeed")
            .expect("noisy probe should not time out");
        assert!(status.success());
        assert_eq!(captured.len(), MAX_PID_PROBE_OUTPUT_BYTES);

        // Verify unix_kill_zero_is_alive sanitizes AppImage env before exec.
        let source = include_str!("staging.rs");
        let body = source
            .split("fn unix_kill_zero_is_alive(pid: u32) -> bool")
            .nth(1)
            .and_then(|rest| rest.split("#[cfg(windows)]").next())
            .expect("unix_kill_zero_is_alive body");
        assert!(
            body.contains("sanitize_inherited_appimage_environment(&mut cmd)"),
            "unix_kill_zero_is_alive must sanitize inherited AppImage env"
        );
    }

    #[test]
    fn staging_owner_pid_reader_rejects_symlinks_and_oversized_files() {
        let temp = tempfile::tempdir().unwrap();
        let pid_str = format!("{}\n", std::process::id());

        let valid_repo = temp.path().join("valid.git");
        fs::create_dir(&valid_repo).unwrap();
        fs::write(valid_repo.join(STAGING_OWNER_PID_FILE), &pid_str).unwrap();
        assert!(staging_repo_has_live_owner(&valid_repo));

        let oversize_repo = temp.path().join("oversize.git");
        fs::create_dir(&oversize_repo).unwrap();
        let mut oversized = pid_str.clone();
        oversized.push_str(&" ".repeat(MAX_STAGING_OWNER_PID_BYTES as usize));
        fs::write(oversize_repo.join(STAGING_OWNER_PID_FILE), oversized).unwrap();
        assert!(!staging_repo_has_live_owner(&oversize_repo));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = temp.path().join("live-pid.txt");
            fs::write(&outside, &pid_str).unwrap();
            let symlink_repo = temp.path().join("symlink.git");
            fs::create_dir(&symlink_repo).unwrap();
            symlink(&outside, symlink_repo.join(STAGING_OWNER_PID_FILE)).unwrap();
            assert!(
                !staging_repo_has_live_owner(&symlink_repo),
                "symlinked vibex-owner.pid must be rejected"
            );
        }
    }
}
