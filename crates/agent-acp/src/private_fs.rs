use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vibex_core::{VibexError, VibexResult};

static PRIVATE_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

pub fn ensure_private_runtime_directory(path: &Path) -> VibexResult<()> {
    if path.exists() {
        let metadata = fs::symlink_metadata(path).map_err(private_fs_error(
            "acp_private_directory_metadata_failed",
            "Private runtime directory metadata could not be read",
        ))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(VibexError::validation(
                "acp_private_directory_invalid",
                "Private runtime directory must be a real directory",
            ));
        }
    } else {
        fs::create_dir_all(path).map_err(private_fs_error(
            "acp_private_directory_create_failed",
            "Private runtime directory could not be created",
        ))?;
        let metadata = fs::symlink_metadata(path).map_err(private_fs_error(
            "acp_private_directory_metadata_failed",
            "Private runtime directory metadata could not be read",
        ))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(VibexError::validation(
                "acp_private_directory_invalid",
                "Private runtime directory must be a real directory",
            ));
        }
    }
    set_private_directory_permissions(path)
}

pub(crate) fn ensure_private_runtime_file(path: &Path) -> VibexResult<()> {
    let metadata = fs::symlink_metadata(path).map_err(private_fs_error(
        "acp_private_file_metadata_failed",
        "Private runtime file metadata could not be read",
    ))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(VibexError::validation(
            "acp_private_file_invalid",
            "Private runtime file must be a real file",
        ));
    }
    set_private_file_permissions(path)
}

pub(crate) fn read_private_regular_file_nofollow_bounded(
    path: &Path,
    max_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    #[cfg(not(unix))]
    {
        let lstat = fs::symlink_metadata(path)?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path must be a regular file",
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }

    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path must be a regular file",
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit"),
        ));
    }

    let initial_cap = usize::try_from(meta.len().min(max_bytes as u64).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit"),
        ));
    }
    Ok(bytes)
}

pub fn write_private_runtime_file_atomic(path: &Path, bytes: &[u8]) -> VibexResult<()> {
    let parent = path.parent().ok_or_else(|| {
        VibexError::validation(
            "acp_private_file_parent_missing",
            "Private runtime file must have a parent directory",
        )
    })?;
    ensure_private_runtime_directory(parent)?;
    if path.exists() {
        let metadata = fs::symlink_metadata(path).map_err(private_fs_error(
            "acp_private_file_metadata_failed",
            "Private runtime file metadata could not be read",
        ))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(VibexError::validation(
                "acp_private_file_invalid",
                "Private runtime file must be a real file",
            ));
        }
    }

    let temporary = private_temporary_path(path)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    configure_private_file_options(&mut options);
    let mut file = options.open(&temporary).map_err(private_fs_error(
        "acp_private_file_create_failed",
        "Private runtime temporary file could not be created",
    ))?;
    let result = (|| {
        file.write_all(bytes).map_err(private_fs_error(
            "acp_private_file_write_failed",
            "Private runtime file could not be written",
        ))?;
        file.sync_all().map_err(private_fs_error(
            "acp_private_file_sync_failed",
            "Private runtime file could not be synchronized",
        ))?;
        drop(file);
        fs::rename(&temporary, path).map_err(private_fs_error(
            "acp_private_file_publish_failed",
            "Private runtime file could not be published",
        ))?;
        ensure_private_runtime_file(path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn private_temporary_path(path: &Path) -> VibexResult<PathBuf> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            VibexError::validation(
                "acp_private_file_name_invalid",
                "Private runtime file name is invalid",
            )
        })?;
    Ok(path.with_file_name(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        PRIVATE_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
    )))
}

#[cfg(unix)]
fn configure_private_file_options(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
fn configure_private_file_options(_options: &mut OpenOptions) {}

#[cfg(unix)]
fn set_private_directory_permissions(path: &Path) -> VibexResult<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(private_fs_error(
        "acp_private_directory_permissions_failed",
        "Private runtime directory permissions could not be applied",
    ))
}

#[cfg(not(unix))]
fn set_private_directory_permissions(_path: &Path) -> VibexResult<()> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> VibexResult<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(private_fs_error(
        "acp_private_file_permissions_failed",
        "Private runtime file permissions could not be applied",
    ))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> VibexResult<()> {
    Ok(())
}

fn private_fs_error(
    code: &'static str,
    message: &'static str,
) -> impl Fn(std::io::Error) -> VibexError {
    move |error| {
        VibexError::storage(code, message).with_diagnostic("kind", error.kind().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn read_private_regular_file_nofollow_bounded_enforces_limits_and_regular_files() {
        let temp = TempDir::new().unwrap();

        let missing = temp.path().join("missing.json");
        assert_eq!(
            read_private_regular_file_nofollow_bounded(&missing, 64)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );

        let exact = temp.path().join("exact.bin");
        fs::write(&exact, vec![b'a'; 64]).unwrap();
        assert_eq!(
            read_private_regular_file_nofollow_bounded(&exact, 64).unwrap(),
            vec![b'a'; 64]
        );

        let oversize = temp.path().join("oversize.bin");
        fs::write(&oversize, vec![b'b'; 65]).unwrap();
        assert_eq!(
            read_private_regular_file_nofollow_bounded(&oversize, 64)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let subdir = temp.path().join("subdir");
        fs::create_dir(&subdir).unwrap();
        assert_eq!(
            read_private_regular_file_nofollow_bounded(&subdir, 64)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            let link = temp.path().join("link.bin");
            symlink(&exact, &link).unwrap();
            assert!(read_private_regular_file_nofollow_bounded(&link, 64).is_err());

            let dangling = temp.path().join("dangling.bin");
            symlink(&missing, &dangling).unwrap();
            assert!(read_private_regular_file_nofollow_bounded(&dangling, 64).is_err());

            let fifo = temp.path().join("pipe.fifo");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
            assert_eq!(
                read_private_regular_file_nofollow_bounded(&fifo, 64)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_directory_and_atomic_file_tighten_modes() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().unwrap();
        let directory = temp.path().join("runtime-home");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o777)).unwrap();
        ensure_private_runtime_directory(&directory).unwrap();
        assert_eq!(
            fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let file = directory.join("config.json");
        write_private_runtime_file_atomic(&file, b"first").unwrap();
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        write_private_runtime_file_atomic(&file, b"second").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"second");
        assert!(fs::read_dir(&directory).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".config.json.tmp-")
        }));
    }

    #[cfg(unix)]
    #[test]
    fn private_paths_reject_final_symlinks_without_touching_targets() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().unwrap();
        let target_directory = temp.path().join("target-directory");
        fs::create_dir(&target_directory).unwrap();
        let directory_link = temp.path().join("directory-link");
        symlink(&target_directory, &directory_link).unwrap();
        assert_eq!(
            ensure_private_runtime_directory(&directory_link)
                .unwrap_err()
                .code,
            "acp_private_directory_invalid"
        );

        let directory = temp.path().join("runtime-home");
        ensure_private_runtime_directory(&directory).unwrap();
        let target_file = temp.path().join("target-file");
        fs::write(&target_file, b"untouched").unwrap();
        let file_link = directory.join("config.json");
        symlink(&target_file, &file_link).unwrap();
        assert_eq!(
            write_private_runtime_file_atomic(&file_link, b"changed")
                .unwrap_err()
                .code,
            "acp_private_file_invalid"
        );
        assert_eq!(fs::read(target_file).unwrap(), b"untouched");
    }
}
