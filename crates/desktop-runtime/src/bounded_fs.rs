//! Symlink-safe, non-blocking, byte-bounded regular-file readers shared across
//! `vibex-desktop-runtime`.

use std::fmt;
use std::fs::OpenOptions;
use std::io::{self, Read as _};
use std::path::Path;

/// Errors returned when reading a regular file via [`read_regular_file_nofollow_bounded`].
#[derive(Debug)]
pub(crate) enum BoundedReadError {
    NotFound(io::Error),
    NotRegularOrSymlink,
    TooLarge { max_bytes: usize },
    Io(io::Error),
}

impl fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(error) | Self::Io(error) => write!(f, "{error}"),
            Self::NotRegularOrSymlink => write!(f, "path is a symlink or not a regular file"),
            Self::TooLarge { max_bytes } => {
                write!(f, "file exceeds maximum allowed size of {max_bytes} bytes")
            }
        }
    }
}

impl std::error::Error for BoundedReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotFound(error) | Self::Io(error) => Some(error),
            Self::NotRegularOrSymlink | Self::TooLarge { .. } => None,
        }
    }
}

/// Opens `path` once without following a final-component symlink and without
/// blocking on FIFOs/devices, verifies the opened handle refers to a regular
/// file, and reads at most `max_bytes` bytes (using `take(max_bytes + 1)`).
pub(crate) fn read_regular_file_nofollow_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedReadError> {
    read_regular_file_bounded_impl(path, max_bytes, false)
}

/// Opens `path` once without blocking on FIFOs/devices (following symlinks so
/// user dotfile / NixOS / home-manager symlinks to regular config files keep
/// working), verifies the opened handle refers to a regular file, and reads at
/// most `max_bytes` bytes (using `take(max_bytes + 1)`).
pub(crate) fn read_regular_file_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedReadError> {
    read_regular_file_bounded_impl(path, max_bytes, true)
}

fn read_regular_file_bounded_impl(
    path: &Path,
    max_bytes: usize,
    follow_symlinks: bool,
) -> Result<Vec<u8>, BoundedReadError> {
    read_regular_file_bounded_with_meta_impl(path, max_bytes, follow_symlinks)
        .map(|(bytes, _)| bytes)
}

fn read_regular_file_bounded_with_meta_impl(
    path: &Path,
    max_bytes: usize,
    follow_symlinks: bool,
) -> Result<(Vec<u8>, std::fs::Metadata), BoundedReadError> {
    #[cfg(not(unix))]
    {
        let meta = if follow_symlinks {
            std::fs::metadata(path)
        } else {
            std::fs::symlink_metadata(path)
        };
        let meta = match meta {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(BoundedReadError::NotFound(error));
            }
            Err(error) => return Err(BoundedReadError::Io(error)),
        };
        if (!follow_symlinks && meta.file_type().is_symlink()) || !meta.file_type().is_file() {
            return Err(BoundedReadError::NotRegularOrSymlink);
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flags = if follow_symlinks {
            libc::O_NONBLOCK
        } else {
            libc::O_NOFOLLOW | libc::O_NONBLOCK
        };
        options.custom_flags(flags);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(BoundedReadError::NotFound(error));
        }
        #[cfg(unix)]
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ELOOP | libc::EISDIR | libc::ENXIO)
            ) =>
        {
            return Err(BoundedReadError::NotRegularOrSymlink);
        }
        #[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
        Err(error) if error.raw_os_error() == Some(libc::EMLINK) => {
            return Err(BoundedReadError::NotRegularOrSymlink);
        }
        Err(error) => return Err(BoundedReadError::Io(error)),
    };

    let meta = file.metadata().map_err(BoundedReadError::Io)?;
    if !meta.file_type().is_file() {
        return Err(BoundedReadError::NotRegularOrSymlink);
    }
    if meta.len() > max_bytes as u64 {
        return Err(BoundedReadError::TooLarge { max_bytes });
    }

    let initial_cap = usize::try_from(meta.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    let limit = (max_bytes as u64).saturating_add(1);
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(BoundedReadError::Io)?;
    if bytes.len() > max_bytes {
        return Err(BoundedReadError::TooLarge { max_bytes });
    }
    Ok((bytes, meta))
}

/// UTF-8 variant of [`read_regular_file_nofollow_bounded`].
pub(crate) fn read_regular_file_to_string_nofollow_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedReadError> {
    let bytes = read_regular_file_nofollow_bounded(path, max_bytes)?;
    String::from_utf8(bytes)
        .map_err(|error| BoundedReadError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))
}

/// UTF-8 variant of [`read_regular_file_nofollow_bounded`] that also returns
/// the opened file handle's modification timestamp in Unix milliseconds without
/// issuing a second TOCTOU path `metadata` call.
pub(crate) fn read_regular_file_to_string_with_mtime_nofollow_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<(String, Option<i64>), BoundedReadError> {
    let (bytes, meta) = read_regular_file_bounded_with_meta_impl(path, max_bytes, false)?;
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|ts| ts.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|dur| i64::try_from(dur.as_millis()).ok());
    let content = String::from_utf8(bytes)
        .map_err(|error| BoundedReadError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    Ok((content, mtime_ms))
}

/// UTF-8 variant of [`read_regular_file_bounded`].
pub(crate) fn read_regular_file_to_string_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<String, BoundedReadError> {
    let bytes = read_regular_file_bounded(path, max_bytes)?;
    String::from_utf8(bytes)
        .map_err(|error| BoundedReadError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_regular_file_up_to_limit_and_rejects_missing_dir_oversize_and_special_files() {
        let dir = tempfile::tempdir().unwrap();

        let missing = dir.path().join("missing.json");
        assert!(matches!(
            read_regular_file_nofollow_bounded(&missing, 64),
            Err(BoundedReadError::NotFound(_))
        ));

        let exact = dir.path().join("exact.bin");
        std::fs::write(&exact, vec![b'a'; 64]).unwrap();
        assert_eq!(
            read_regular_file_nofollow_bounded(&exact, 64).unwrap(),
            vec![b'a'; 64]
        );

        let oversize = dir.path().join("oversize.bin");
        std::fs::write(&oversize, vec![b'b'; 65]).unwrap();
        assert!(matches!(
            read_regular_file_nofollow_bounded(&oversize, 64),
            Err(BoundedReadError::TooLarge { max_bytes: 64 })
        ));

        let subdir = dir.path().join("subdir");
        std::fs::create_dir_all(&subdir).unwrap();
        assert!(matches!(
            read_regular_file_nofollow_bounded(&subdir, 64),
            Err(BoundedReadError::NotRegularOrSymlink)
        ));

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            let link = dir.path().join("link.bin");
            symlink(&exact, &link).unwrap();
            assert!(matches!(
                read_regular_file_nofollow_bounded(&link, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));

            let dangling = dir.path().join("dangling.bin");
            symlink(&missing, &dangling).unwrap();
            assert!(matches!(
                read_regular_file_nofollow_bounded(&dangling, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));

            let fifo = dir.path().join("pipe.fifo");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert!(matches!(
                read_regular_file_nofollow_bounded(&fifo, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));
        }
    }

    #[test]
    fn read_regular_file_bounded_allows_regular_symlinks_and_rejects_non_regular_or_oversize() {
        let dir = tempfile::tempdir().unwrap();

        let missing = dir.path().join("missing.toml");
        assert!(matches!(
            read_regular_file_to_string_bounded(&missing, 64),
            Err(BoundedReadError::NotFound(_))
        ));

        let exact = dir.path().join("exact.toml");
        std::fs::write(&exact, "model = \"gpt-5\"\n").unwrap();
        assert_eq!(
            read_regular_file_to_string_bounded(&exact, 64).unwrap(),
            "model = \"gpt-5\"\n"
        );

        let oversize = dir.path().join("oversize.toml");
        std::fs::write(&oversize, vec![b'x'; 65]).unwrap();
        assert!(matches!(
            read_regular_file_bounded(&oversize, 64),
            Err(BoundedReadError::TooLarge { max_bytes: 64 })
        ));

        let invalid_utf8 = dir.path().join("invalid.bin");
        std::fs::write(&invalid_utf8, [0xff, 0xfe]).unwrap();
        assert!(matches!(
            read_regular_file_to_string_bounded(&invalid_utf8, 64),
            Err(BoundedReadError::Io(ref err)) if err.kind() == io::ErrorKind::InvalidData
        ));

        let subdir = dir.path().join("subdir");
        std::fs::create_dir_all(&subdir).unwrap();
        assert!(matches!(
            read_regular_file_bounded(&subdir, 64),
            Err(BoundedReadError::NotRegularOrSymlink)
        ));

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            let link = dir.path().join("link.toml");
            symlink(&exact, &link).unwrap();
            assert_eq!(
                read_regular_file_to_string_bounded(&link, 64).unwrap(),
                "model = \"gpt-5\"\n"
            );

            let oversize_link = dir.path().join("oversize-link.toml");
            symlink(&oversize, &oversize_link).unwrap();
            assert!(matches!(
                read_regular_file_bounded(&oversize_link, 64),
                Err(BoundedReadError::TooLarge { max_bytes: 64 })
            ));

            let dir_link = dir.path().join("dir-link");
            symlink(&subdir, &dir_link).unwrap();
            assert!(matches!(
                read_regular_file_bounded(&dir_link, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));

            let dangling = dir.path().join("dangling.toml");
            symlink(&missing, &dangling).unwrap();
            assert!(matches!(
                read_regular_file_bounded(&dangling, 64),
                Err(BoundedReadError::NotFound(_))
            ));

            let fifo = dir.path().join("pipe.fifo");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert!(matches!(
                read_regular_file_bounded(&fifo, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));

            let fifo_link = dir.path().join("fifo-link");
            symlink(&fifo, &fifo_link).unwrap();
            assert!(matches!(
                read_regular_file_bounded(&fifo_link, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));
        }
    }

    #[test]
    fn read_regular_file_to_string_with_mtime_nofollow_bounded_returns_mtime_and_rejects_special() {
        let dir = tempfile::tempdir().unwrap();

        let missing = dir.path().join("missing.json");
        assert!(matches!(
            read_regular_file_to_string_with_mtime_nofollow_bounded(&missing, 64),
            Err(BoundedReadError::NotFound(_))
        ));

        let valid = dir.path().join("valid.json");
        std::fs::write(&valid, r#"{"ok":true}"#).unwrap();
        let (content, mtime_ms) =
            read_regular_file_to_string_with_mtime_nofollow_bounded(&valid, 64).unwrap();
        assert_eq!(content, r#"{"ok":true}"#);
        assert!(mtime_ms.is_some_and(|ms| ms > 0));

        let oversize = dir.path().join("oversize.json");
        std::fs::write(&oversize, "x".repeat(65)).unwrap();
        assert!(matches!(
            read_regular_file_to_string_with_mtime_nofollow_bounded(&oversize, 64),
            Err(BoundedReadError::TooLarge { max_bytes: 64 })
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let link = dir.path().join("link.json");
            symlink(&valid, &link).unwrap();
            assert!(matches!(
                read_regular_file_to_string_with_mtime_nofollow_bounded(&link, 64),
                Err(BoundedReadError::NotRegularOrSymlink)
            ));
        }
    }
}
