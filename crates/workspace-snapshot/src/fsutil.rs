//! Filesystem helpers that never follow symlinks.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use vibex_core::{VibexError, VibexResult};

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Recursively deletes `path` without following symlinks. Read-only files
/// (git object packs on Windows) are made writable first.
pub(crate) fn remove_tree(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let file_type = metadata.file_type();
    if file_type.is_dir() {
        for entry in fs::read_dir(path)? {
            remove_tree(&entry?.path())?;
        }
        return fs::remove_dir(path);
    }
    clear_readonly(path, &metadata);
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        // A Windows directory symlink or junction is removed as a directory.
        Err(error) if file_type.is_symlink() => fs::remove_dir(path).map_err(|_| error),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn clear_readonly(path: &Path, metadata: &fs::Metadata) {
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

#[cfg(not(windows))]
fn clear_readonly(_path: &Path, _metadata: &fs::Metadata) {}

/// Whether a directory is missing or empty.
pub(crate) fn is_missing_or_empty_dir(path: &Path) -> VibexResult<bool> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(io_error("port_target_unwritable", path, &error)),
        Ok(metadata) if metadata.is_dir() => Ok(fs::read_dir(path)
            .map_err(|error| io_error("port_target_unwritable", path, &error))?
            .next()
            .is_none()),
        Ok(_) => Err(VibexError::validation(
            "workspace_root_not_directory",
            "workspace root must be a directory",
        )
        .with_diagnostic("path", path.display().to_string())),
    }
}

pub(crate) fn io_error(code: &'static str, path: &Path, error: &io::Error) -> VibexError {
    VibexError::storage(code, "workspace snapshot filesystem operation failed")
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", error.to_string())
}

/// Joins a validated `/`-separated relative path onto `root`.
pub(crate) fn join_relative(root: &Path, rel_path: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for segment in rel_path.split('/') {
        path.push(segment);
    }
    path
}

/// Whether any directory between `root` and `rel_path`'s parent is a symlink
/// (or not a directory), in which case the path does not live inside `root`.
pub(crate) fn has_unsafe_ancestor(root: &Path, rel_path: &str) -> bool {
    let mut current = root.to_path_buf();
    let mut segments = rel_path.split('/').peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            break;
        }
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return true;
            }
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}

/// Converts a path printed by git (`C:/x/y` on Windows) to the native form.
pub(crate) fn native_path_string(raw: &str) -> String {
    if cfg!(windows) {
        raw.replace('/', "\\")
    } else {
        raw.to_string()
    }
}

/// Best-effort identity comparison of two directories.
pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => {
            let normalize = |path: &Path| {
                let text = path.to_string_lossy().replace('\\', "/");
                let text = text.trim_end_matches('/').to_string();
                if cfg!(windows) {
                    text.to_lowercase()
                } else {
                    text
                }
            };
            normalize(left) == normalize(right)
        }
    }
}

/// Returns an absolute form of `path` without resolving symlinks.
pub(crate) fn absolute(path: &Path) -> VibexResult<PathBuf> {
    std::path::absolute(path).map_err(|error| io_error("snapshot_path_invalid", path, &error))
}

#[cfg(unix)]
pub(crate) const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

#[derive(Debug)]
pub(crate) enum BoundedReadError {
    Io(io::Error),
    TooLarge,
}

/// Opens a regular file once without following symlinks and verifies that the
/// opened handle refers to the exact same regular file inspected by `lstat`.
pub(crate) fn open_regular_file_nofollow(path: &Path) -> io::Result<(fs::File, fs::Metadata)> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }

    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "opened handle is not a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file changed concurrently while opening",
            ));
        }
    }
    Ok((file, fstat))
}

/// Reads a regular non-symlink file capped at `max_bytes`.
pub(crate) fn read_regular_file_nofollow_bounded(
    path: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, BoundedReadError> {
    use std::io::Read as _;

    let (file, fstat) = open_regular_file_nofollow(path).map_err(BoundedReadError::Io)?;
    if fstat.len() > max_bytes {
        return Err(BoundedReadError::TooLarge);
    }
    let capacity = usize::try_from(fstat.len().min(max_bytes).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(BoundedReadError::Io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(BoundedReadError::TooLarge);
    }
    Ok(bytes)
}
