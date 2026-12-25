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
    #[cfg(not(unix))]
    {
        let lstat = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(BoundedReadError::NotFound(error));
            }
            Err(error) => return Err(BoundedReadError::Io(error)),
        };
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return Err(BoundedReadError::NotRegularOrSymlink);
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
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
    Ok(bytes)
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
}
