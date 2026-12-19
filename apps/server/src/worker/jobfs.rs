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

/// Writes `bytes` to a new private file at `path` and syncs it; fails if
/// anything already exists there.
pub fn write_private_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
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

/// Makes a rename in `path`'s directory durable (best effort; a no-op where
/// directories cannot be synced).
pub fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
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

/// Counts what is under `root` and makes every directory in it fully
/// accessible to the owner, top-down, so `remove_dir_all` can delete it.
#[cfg(not(unix))]
fn count_and_unlock(root: &Path, stats: &mut WipeStats) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(metadata) = std::fs::symlink_metadata(&dir)
            && metadata.is_dir()
        {
            let mut permissions = metadata.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&dir, permissions);
        }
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

/// Counts what is under `root` and makes every directory in it fully
/// accessible to the owner, top-down, so `remove_dir_all` can delete it.
///
/// Each directory is unlocked through its *parent's* descriptor before it is
/// opened: `fstatat(AT_SYMLINK_NOFOLLOW)` confirms the entry is a directory,
/// `fchmodat` adds `u+rwx`, and only then is it opened with `O_NOFOLLOW` and
/// its device/inode compared with what `fstatat` saw. So a `chmod 000`
/// directory never has to be readable to be unlocked, a link is never
/// followed into, and an entry swapped between the checks is not descended.
#[cfg(unix)]
fn count_and_unlock(root: &Path, stats: &mut WipeStats) {
    use std::os::unix::ffi::OsStrExt as _;
    let (Some(parent), Some(name)) = (root.parent(), root.file_name()) else {
        return;
    };
    let Ok(parent) = std::ffi::CString::new(parent.as_os_str().as_bytes()) else {
        return;
    };
    let Ok(name) = std::ffi::CString::new(name.as_bytes()) else {
        return;
    };
    // SAFETY: a plain open of a NUL-terminated path; the descriptor is closed below.
    let parent_fd = unsafe {
        libc::open(
            parent.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if parent_fd < 0 {
        return;
    }
    unlock_child(parent_fd, &name, stats, 0, false);
    // SAFETY: `parent_fd` is a descriptor this function opened.
    unsafe {
        libc::close(parent_fd);
    }
}

/// Deeper trees are left to `remove_dir_all`; if it cannot delete them the
/// wipe fails its verification and the worker turns unhealthy.
#[cfg(unix)]
const MAX_UNLOCK_DEPTH: usize = 512;

/// Unlocks, counts and descends into `name` inside the directory `parent_fd`.
/// `count` is false for the job root itself, which the caller counts.
#[cfg(unix)]
fn unlock_child(
    parent_fd: libc::c_int,
    name: &std::ffi::CStr,
    stats: &mut WipeStats,
    depth: usize,
    count: bool,
) {
    // SAFETY: `stat` is plain data that `fstatat` fills in.
    let mut seen: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid descriptor, NUL-terminated name, out-pointer to `seen`.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut seen,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return;
    }
    let kind = seen.st_mode & libc::S_IFMT;
    if count {
        match kind {
            libc::S_IFLNK => stats.symlinks += 1,
            libc::S_IFDIR => stats.dirs += 1,
            libc::S_IFREG => {
                stats.files += 1;
                stats.bytes = stats
                    .bytes
                    .saturating_add(u64::try_from(seen.st_size).unwrap_or(0));
            }
            _ => stats.files += 1,
        }
    }
    if kind != libc::S_IFDIR || depth > MAX_UNLOCK_DEPTH {
        return;
    }
    let mode = (seen.st_mode | 0o700) & 0o7777;
    // SAFETY: valid descriptor and NUL-terminated name; no pointers retained.
    unsafe {
        libc::fchmodat(parent_fd, name.as_ptr(), mode, 0);
    }
    // SAFETY: valid descriptor and NUL-terminated name.
    let dir_fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return;
    }
    // SAFETY: as above.
    let mut opened: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `dir_fd` is open; out-pointer to `opened`.
    let same = unsafe { libc::fstat(dir_fd, &mut opened) } == 0
        && opened.st_dev == seen.st_dev
        && opened.st_ino == seen.st_ino;
    if !same {
        // SAFETY: `dir_fd` is a descriptor this function opened.
        unsafe {
            libc::close(dir_fd);
        }
        return;
    }
    // SAFETY: `dir_fd` is open; on success `fdopendir` owns it and
    // `closedir` below closes it.
    let dir = unsafe { libc::fdopendir(dir_fd) };
    if dir.is_null() {
        // SAFETY: `fdopendir` failed, so the descriptor is still ours.
        unsafe {
            libc::close(dir_fd);
        }
        return;
    }
    let mut children = Vec::new();
    loop {
        // SAFETY: `dir` is a valid stream until `closedir`.
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        // SAFETY: `readdir` returned a valid entry whose name is NUL-terminated.
        let child = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        let bytes = child.to_bytes();
        if bytes != b"." && bytes != b".." {
            children.push(child.to_owned());
        }
    }
    for child in &children {
        // SAFETY: `dirfd` of a valid stream is a valid descriptor.
        unlock_child(unsafe { libc::dirfd(dir) }, child, stats, depth + 1, true);
    }
    // SAFETY: `dir` came from `fdopendir` and is closed exactly once.
    unsafe {
        libc::closedir(dir);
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

    /// Runs as an ordinary user: the locked directories cannot be listed or
    /// opened for reading, so the wipe has to unlock them through their
    /// parent. (As root the same test passes trivially; the guard below
    /// proves the lock is real when it is not.)
    #[cfg(unix)]
    #[test]
    fn wipe_never_follows_a_planted_link_and_unlocks_locked_dirs() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("links");
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
        let job = root.join("job");
        std::fs::create_dir_all(job.join("ws/locked/inner")).unwrap();
        std::fs::write(job.join("ws/locked/f"), b"x").unwrap();
        std::fs::write(job.join("ws/locked/inner/g"), b"yy").unwrap();
        std::os::unix::fs::symlink(&outside, job.join("ws/escape")).unwrap();
        // Lock bottom-up, the way a job would: a mode-000 directory inside
        // another mode-000 directory.
        for dir in ["ws/locked/inner", "ws/locked"] {
            std::fs::set_permissions(job.join(dir), std::fs::Permissions::from_mode(0o000))
                .unwrap();
        }
        // SAFETY: `geteuid` has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            assert!(
                std::fs::read_dir(job.join("ws/locked")).is_err(),
                "the directory must really be unreadable for this user"
            );
        }
        // An unreadable directory counts as over quota.
        assert_eq!(disk_usage(&job, u64::MAX, 100), None);

        let stats = wipe_dir(&job);
        assert!(stats.verified_absent, "{stats:?}");
        assert_eq!(stats.symlinks, 1);
        assert_eq!(stats.files, 2);
        assert_eq!(stats.bytes, 3);
        // job, ws, locked, inner
        assert_eq!(stats.dirs, 4);
        assert!(!job.exists());
        assert!(
            outside.join("keep.txt").exists(),
            "the link target survives"
        );
        let mode = std::fs::metadata(&outside).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o777,
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            "the link target's mode is untouched"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
