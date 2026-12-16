//! Job directories on the worker: private creation, size accounting, and the
//! verified wipe behind every receipt.
//!
//! Nothing here follows a symbolic link. A job controls everything inside its
//! directory, so a link it planted must never steer a size walk, a permission
//! change or a delete outside of it.

use std::io;
use std::path::Path;

/// What a wipe removed and whether the directory is really gone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WipeStats {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub bytes: u64,
    pub verified_absent: bool,
}

/// Creates `path` (and missing parents) and makes it private to the worker's
/// OS user.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes `bytes` to `path` with owner-only permissions, replacing it.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

/// Bytes held by regular files under `root`, stopping early once the total
/// passes `stop_after` or the walk passes `max_entries` (an inode bomb counts
/// as over quota). Returns `None` when it stopped early, and also when a
/// directory cannot be read: a job must not hide what it stores behind a
/// `chmod 000`, so an unreadable directory counts as over quota.
pub fn disk_usage(root: &Path, stop_after: u64, max_entries: u64) -> Option<u64> {
    let mut total = 0u64;
    let mut entries = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let read = match std::fs::read_dir(&dir) {
            Ok(read) => read,
            // Deleted by the job while we walked: nothing to count.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for entry in read.flatten() {
            entries += 1;
            if entries > max_entries {
                return None;
            }
            let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else if metadata.is_file() {
                total = total.saturating_add(metadata.len());
                if total > stop_after {
                    return None;
                }
            }
        }
    }
    Some(total)
}

/// Deletes `root` and everything under it, counting what it removes, then
/// checks that it is gone.
///
/// The count walk never follows links and makes each directory writable
/// through a handle opened with `O_NOFOLLOW`, so a job that `chmod 000`'d a
/// directory cannot keep its files alive. The delete itself is
/// `std::fs::remove_dir_all`, which does not follow links either (it walks
/// with `openat`/`unlinkat` on Unix).
pub fn wipe_dir(root: &Path) -> WipeStats {
    let mut stats = WipeStats::default();
    match std::fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            stats.verified_absent = true;
            return stats;
        }
        Ok(metadata) if !metadata.is_dir() => {
            // Never a directory we created; remove the entry itself.
            count_entry(&metadata, &mut stats);
            let _ = std::fs::remove_file(root);
            stats.verified_absent = is_absent(root);
            return stats;
        }
        _ => {}
    }
    count_and_unlock(root, &mut stats);
    stats.dirs += 1;
    let mut removed = std::fs::remove_dir_all(root);
    if removed.is_err() {
        // A permission bit the first pass could not reach (it raced a
        // still-dying process, say): unlock again and retry once.
        let mut again = WipeStats::default();
        count_and_unlock(root, &mut again);
        removed = std::fs::remove_dir_all(root);
    }
    let _ = removed;
    stats.verified_absent = is_absent(root);
    stats
}

fn is_absent(path: &Path) -> bool {
    matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

fn count_entry(metadata: &std::fs::Metadata, stats: &mut WipeStats) {
    if metadata.file_type().is_symlink() {
        stats.symlinks += 1;
    } else if metadata.is_dir() {
        stats.dirs += 1;
    } else {
        stats.files += 1;
        if metadata.is_file() {
            stats.bytes = stats.bytes.saturating_add(metadata.len());
        }
    }
}

fn count_and_unlock(root: &Path, stats: &mut WipeStats) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        unlock_dir(&dir);
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            count_entry(&metadata, stats);
            if metadata.is_dir() {
                stack.push(path);
            }
        }
    }
}

/// Gives the owner full access to `dir` without following a link at `dir`.
fn unlock_dir(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Ok(handle) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(dir)
            && let Ok(metadata) = handle.metadata()
        {
            let mode = metadata.permissions().mode() | 0o700;
            let _ = handle.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777));
        }
    }
    #[cfg(not(unix))]
    {
        if let Ok(metadata) = std::fs::symlink_metadata(dir)
            && metadata.is_dir()
        {
            let mut permissions = metadata.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(dir, permissions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "vibex-jobfs-{label}-{}",
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn wipe_counts_what_it_removes_and_verifies_absence() {
        let root = scratch("wipe");
        let job = root.join("job");
        std::fs::create_dir_all(job.join("ws/src")).unwrap();
        std::fs::write(job.join("ws/a.txt"), b"hello").unwrap();
        std::fs::write(job.join("ws/src/b.rs"), vec![0u8; 1000]).unwrap();
        assert_eq!(disk_usage(&job, u64::MAX, 1_000), Some(1005));
        assert_eq!(disk_usage(&job, 100, 1_000), None, "stops once over");
        assert_eq!(disk_usage(&job, u64::MAX, 2), None, "too many entries");

        let stats = wipe_dir(&job);
        assert!(stats.verified_absent);
        assert_eq!(stats.files, 2);
        assert_eq!(stats.bytes, 1005);
        // job, ws, ws/src
        assert_eq!(stats.dirs, 3);
        assert!(!job.exists());
        // Wiping what is already gone is verified and removes nothing.
        assert_eq!(
            wipe_dir(&job),
            WipeStats {
                verified_absent: true,
                ..WipeStats::default()
            }
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn wipe_never_follows_a_planted_link_and_unlocks_locked_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("links");
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let job = root.join("job");
        std::fs::create_dir_all(job.join("ws/locked")).unwrap();
        std::fs::write(job.join("ws/locked/f"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, job.join("ws/escape")).unwrap();
        std::fs::set_permissions(
            job.join("ws/locked"),
            std::fs::Permissions::from_mode(0o000),
        )
        .unwrap();
        // An unreadable directory counts as over quota.
        assert_eq!(disk_usage(&job, u64::MAX, 100), None);

        let stats = wipe_dir(&job);
        assert!(stats.verified_absent);
        assert_eq!(stats.symlinks, 1);
        assert_eq!(stats.files, 1);
        assert!(
            outside.join("keep.txt").exists(),
            "the link target survives"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
