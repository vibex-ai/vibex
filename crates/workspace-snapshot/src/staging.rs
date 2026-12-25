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

use crate::fsutil::{io_error, remove_tree};
use crate::git::{Git, ObjectFormat};

pub const STAGING_REPO_PREFIX: &str = "vibex-snapshot-";
pub const STAGING_REPO_SUFFIX: &str = ".git";
const STAGING_OWNER_PID_FILE: &str = "vibex-owner.pid";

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
    let Ok(raw) = fs::read_to_string(repo_path.join(STAGING_OWNER_PID_FILE)) else {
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

#[cfg(unix)]
fn unix_kill_zero_is_alive(pid: u32) -> bool {
    if i32::try_from(pid).is_err() {
        return false;
    }
    let pid_arg = pid.to_string();
    let probe = |program: &str| {
        std::process::Command::new(program)
            .args(["-0", &pid_arg])
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
    };
    let Ok(output) = probe("/bin/kill").or_else(|_| probe("kill")) else {
        return true;
    };
    if output.status.success() {
        return true;
    }
    !String::from_utf8_lossy(&output.stderr)
        .to_ascii_lowercase()
        .contains("no such process")
}

#[cfg(windows)]
fn windows_pid_is_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt as _;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let filter = format!("PID eq {pid}");
    let Ok(output) = std::process::Command::new("tasklist")
        .args(["/FI", &filter, "/NH", "/FO", "CSV"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return true;
    };
    if !output.status.success() {
        return true;
    }
    let needle = format!(",\"{pid}\",");
    String::from_utf8_lossy(&output.stdout).contains(&needle)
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
}
