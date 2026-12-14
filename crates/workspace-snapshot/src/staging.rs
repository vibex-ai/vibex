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
        fs::write(&alternates, format!("{source}\n"))
            .map_err(|error| io_error("snapshot_staging_failed", &alternates, &error))?;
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
        if is_stale(metadata.modified().ok(), now, min_age) && remove_tree(&entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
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
}
