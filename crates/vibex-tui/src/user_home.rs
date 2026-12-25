//! Where a client's own files live, on every platform Vibex ships.
//!
//! The TUI reads three environment variables that name a home outright, and
//! falls back to the user's own home directory when none of them is set. That
//! fallback is the only part that is platform-specific: `HOME` is a POSIX
//! convention, and Windows sets `USERPROFILE` instead. Reading `HOME` alone
//! therefore leaves the client unable to resolve a home at all on a stock
//! Windows shell, where the desktop app — which resolves through the same
//! library this module uses — finds one without trouble.
//!
//! Every reader that needs "the user's home directory" goes through
//! [`user_home`], so the two clients agree about where that is.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum size accepted when loading TUI preference and state files.
pub(crate) const TUI_PREFS_MAX_BYTES: usize = 4 * 1024 * 1024;

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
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

/// Error returned by [`read_regular_image_file_bounded`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoundedImageReadError {
    /// The file exceeds the configured image byte cap.
    TooLarge,
    /// The path does not exist, is not a regular file, changed during open, or
    /// could not be read.
    Unavailable,
}

/// Reads an image file up to `max_bytes` from a single regular-file handle.
///
/// Symlinks that resolve to a regular file are permitted (so users can attach
/// symlinked screenshots), while directories, FIFOs, and special devices are
/// rejected before opening and verified against TOCTOU swaps via `(dev, ino)`
/// on Unix.
pub(crate) fn read_regular_image_file_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedImageReadError> {
    let pre_meta = fs::metadata(path).map_err(|_| BoundedImageReadError::Unavailable)?;
    if !pre_meta.is_file() {
        return Err(BoundedImageReadError::Unavailable);
    }
    if pre_meta.len() > max_bytes as u64 {
        return Err(BoundedImageReadError::TooLarge);
    }
    let file = File::open(path).map_err(|_| BoundedImageReadError::Unavailable)?;
    let post_meta = file
        .metadata()
        .map_err(|_| BoundedImageReadError::Unavailable)?;
    if !post_meta.is_file() {
        return Err(BoundedImageReadError::Unavailable);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if pre_meta.dev() != post_meta.dev() || pre_meta.ino() != post_meta.ino() {
            return Err(BoundedImageReadError::Unavailable);
        }
    }
    if post_meta.len() > max_bytes as u64 {
        return Err(BoundedImageReadError::TooLarge);
    }
    let cap = usize::try_from(post_meta.len()).unwrap_or(0).min(max_bytes);
    let mut bytes = Vec::with_capacity(cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| BoundedImageReadError::Unavailable)?;
    if bytes.len() > max_bytes {
        return Err(BoundedImageReadError::TooLarge);
    }
    Ok(bytes)
}

/// Reads a private non-symlink regular UTF-8 file up to `max_bytes`, defending
/// against symlink traversal and TOCTOU path swaps via `symlink_metadata`,
/// `O_NOFOLLOW`, and Unix `(dev, ino)` verification.
pub(crate) fn read_private_regular_utf8_bounded(
    path: &Path,
    max_bytes: usize,
) -> io::Result<String> {
    let lstat = fs::symlink_metadata(path)?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing symlink or non-regular file: {}", path.display()),
        ));
    }
    if lstat.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit: {}", path.display()),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(unix_o_nofollow_flag());
    }
    let file = options.open(path)?;
    let fstat = file.metadata()?;
    if !fstat.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing non-regular file: {}", path.display()),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if lstat.dev() != fstat.dev() || lstat.ino() != fstat.ino() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("file changed while opening: {}", path.display()),
            ));
        }
    }
    if fstat.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit: {}", path.display()),
        ));
    }
    let cap = usize::try_from(fstat.len()).unwrap_or(0).min(max_bytes);
    let mut bytes = Vec::with_capacity(cap);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes}-byte limit: {}", path.display()),
        ));
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

static PRIVATE_ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to `path` atomically through a unique hidden sibling
/// temporary file with private (`0600` on Unix) permissions.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let Some(file_name) = path.file_name().filter(|name| !name.is_empty()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "atomic write path must include a file name",
        ));
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..64 {
        let seq = PRIVATE_ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{seq}"));
        let tmp_path = path.with_file_name(tmp_name);

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&tmp_path);
                        return Err(error);
                    }
                }
                opened = Some((tmp_path, file));
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temporary file for atomic write",
        ));
    };

    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    if let Err(error) = rename_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }

    Ok(())
}

fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

/// The current user's home directory.
///
/// `dirs` resolves the platform's own answer — `HOME` on Unix, the known
/// folder API (backed by `USERPROFILE`) on Windows — instead of assuming a
/// POSIX variable is exported. It is already in the workspace graph through
/// the database crate, so this adds no package.
pub fn user_home() -> Option<PathBuf> {
    dirs::home_dir().filter(|path| !path.as_os_str().is_empty())
}

/// The `.vibex` directory under the user's home, which every client treats as
/// the default place its own files live.
pub fn default_vibex_home() -> Option<PathBuf> {
    user_home().map(|home| home.join(".vibex"))
}

pub(crate) fn non_empty_env_path(value: OsString) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(text) = value.to_str()
        && text.trim().is_empty()
    {
        return None;
    }
    Some(PathBuf::from(value))
}

/// Resolves `<vibex_home>/tmp` from an optional `VIBEX_HOME` value and the
/// default `~/.vibex` location.
pub(crate) fn vibex_tmp_dir_from(
    env_vibex_home: Option<OsString>,
    default_home: Option<PathBuf>,
) -> Option<PathBuf> {
    env_vibex_home
        .and_then(non_empty_env_path)
        .or(default_home)
        .map(|home| home.join("tmp"))
}

pub(crate) fn vibex_home_env_value() -> Option<OsString> {
    #[cfg(test)]
    if let Some(overridden) = TEST_VIBEX_HOME.with(|cell| cell.borrow().clone()) {
        return overridden.map(PathBuf::into_os_string);
    }
    std::env::var_os("VIBEX_HOME")
}

/// The user-private temporary directory (`$VIBEX_HOME/tmp` or `~/.vibex/tmp`).
pub(crate) fn vibex_tmp_dir() -> Option<PathBuf> {
    vibex_tmp_dir_from(vibex_home_env_value(), default_vibex_home())
}

#[cfg(test)]
thread_local! {
    static TEST_VIBEX_HOME: std::cell::RefCell<Option<Option<PathBuf>>> =
        const { std::cell::RefCell::new(None) };
}

/// Safe, thread-local `VIBEX_HOME` override for unit tests so parallel tests
/// never mutate process-wide environment variables or pollute `~/.vibex`.
#[cfg(test)]
pub(crate) struct ScopedTestVibexHome {
    previous: Option<Option<PathBuf>>,
}

#[cfg(test)]
impl ScopedTestVibexHome {
    pub(crate) fn set(path: impl Into<PathBuf>) -> Self {
        let previous = TEST_VIBEX_HOME.with(|cell| cell.replace(Some(Some(path.into()))));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for ScopedTestVibexHome {
    fn drop(&mut self) {
        let previous = self.previous.take();
        TEST_VIBEX_HOME.with(|cell| {
            *cell.borrow_mut() = previous;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_home_is_absolute_and_not_empty() {
        let Some(home) = user_home() else {
            // A container can run with no home at all; the resolver reports
            // `None` there rather than inventing a directory.
            return;
        };
        assert!(home.is_absolute(), "user home must be absolute: {home:?}");
        assert!(!home.as_os_str().is_empty());
    }

    #[test]
    fn the_default_vibex_home_sits_under_the_user_home() {
        let Some(home) = user_home() else {
            return;
        };
        let Some(vibex) = default_vibex_home() else {
            panic!("a resolved user home must yield a vibex home");
        };
        assert_eq!(vibex, home.join(".vibex"));
    }

    fn tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("read_dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn write_private_atomic_enforces_0600_overwrites_and_cleans_up_temp_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let nested_path = dir.path().join("nested").join("prefs.json");

        write_private_atomic(&nested_path, b"{\"v\":1}").expect("initial nested write");
        assert_eq!(fs::read(&nested_path).unwrap(), b"{\"v\":1}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&nested_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(tmp_entries(nested_path.parent().unwrap()).is_empty());

        // Pre-existing 0644 file must be atomically replaced with a 0600 file.
        let existing_path = dir.path().join("existing.json");
        fs::write(&existing_path, b"old").expect("seed existing file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&existing_path, fs::Permissions::from_mode(0o644))
                .expect("set 0644 mode");
            assert_eq!(
                fs::metadata(&existing_path).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
        write_private_atomic(&existing_path, b"updated").expect("overwrite existing file");
        assert_eq!(fs::read(&existing_path).unwrap(), b"updated");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&existing_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(tmp_entries(dir.path()).is_empty());

        // Rename failure over an existing directory must clean up sibling temp files.
        let blocking_dir = dir.path().join("blocked.json");
        fs::create_dir(&blocking_dir).expect("create blocking directory");
        assert!(
            write_private_atomic(&blocking_dir, b"blocked").is_err(),
            "rename over an existing directory must fail"
        );
        assert!(
            tmp_entries(dir.path()).is_empty(),
            "failed write_private_atomic must leave zero .tmp. files behind"
        );

        let invalid =
            write_private_atomic(Path::new(""), b"empty").expect_err("empty path must be rejected");
        assert_eq!(invalid.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    fn write_private_atomic_replaces_symlink_without_writing_through_it() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let dir = tempfile::tempdir().expect("tempdir");
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, b"untouched").expect("seed victim file");
        let link = dir.path().join("prefs-link.json");
        symlink(&victim, &link).expect("create symlink");

        write_private_atomic(&link, b"replacement").expect("atomic symlink replacement");

        assert_eq!(
            fs::read(&victim).unwrap(),
            b"untouched",
            "write_private_atomic must not write through an existing symlink"
        );
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "target symlink must be replaced with a regular file"
        );
        assert_eq!(fs::read(&link).unwrap(), b"replacement");
        let mode = fs::metadata(&link).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(tmp_entries(dir.path()).is_empty());
    }

    #[test]
    #[ignore = "invoked as an isolated subprocess by user_home tests"]
    fn write_private_atomic_bare_relative_helper() {
        if std::env::var_os("VIBEX_TUI_USER_HOME_BARE_RELATIVE").is_none() {
            return;
        }
        let path = Path::new("bare-prefs.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        write_private_atomic(path, b"bare-relative-ok")
            .expect("bare relative filename must succeed");
    }

    #[test]
    fn write_private_atomic_supports_bare_relative_filename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = std::process::Command::new(std::env::current_exe().expect("current_exe"))
            .current_dir(dir.path())
            .args([
                "--exact",
                "user_home::tests::write_private_atomic_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_TUI_USER_HOME_BARE_RELATIVE", "1")
            .output()
            .expect("run bare relative subprocess helper");
        assert!(
            output.status.success(),
            "bare relative helper failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let target = dir.path().join("bare-prefs.json");
        assert_eq!(fs::read(&target).unwrap(), b"bare-relative-ok");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(tmp_entries(dir.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn tui_persistence_callers_write_private_0600_files() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("tempdir");
        let queue_path = dir.path().join("tui-queue.json");
        let notify_path = dir.path().join("tui-notify.json");
        let runtime_path = dir.path().join("tui-runtime.json");
        let interface_path = dir.path().join("tui-interface.json");
        let keymap_path = dir.path().join("tui-keys.toml");

        crate::queue_prefs::HeldQueue::default().save(Some(&queue_path));
        crate::notify::NotifyPreferences::default().save(Some(&notify_path));
        crate::runtime_prefs::RuntimePreferences::default().save(Some(&runtime_path));
        crate::interface_prefs::InterfacePreferences::default().save(Some(&interface_path));
        crate::keymap::Keymap::built_in()
            .save(&keymap_path)
            .expect("save keymap");

        for path in [
            &queue_path,
            &notify_path,
            &runtime_path,
            &interface_path,
            &keymap_path,
        ] {
            let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "expected 0600 mode for {}", path.display());
        }
        assert!(tmp_entries(dir.path()).is_empty());
    }

    #[test]
    fn read_private_regular_utf8_bounded_enforces_type_symlink_and_size_caps() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Missing file preserves NotFound.
        let missing = read_private_regular_utf8_bounded(&dir.path().join("absent.json"), 64)
            .expect_err("missing file must fail");
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);

        // Directory is rejected.
        let directory_err = read_private_regular_utf8_bounded(dir.path(), 64)
            .expect_err("directory must be rejected");
        assert_eq!(directory_err.kind(), io::ErrorKind::InvalidInput);

        // Regular file within cap succeeds.
        let ok_path = dir.path().join("ok.json");
        fs::write(&ok_path, "{\"ok\":true}").unwrap();
        assert_eq!(
            read_private_regular_utf8_bounded(&ok_path, 64).unwrap(),
            "{\"ok\":true}"
        );

        // Oversized regular file is rejected.
        let oversized = dir.path().join("big.json");
        fs::write(&oversized, "x".repeat(65)).unwrap();
        let big_err = read_private_regular_utf8_bounded(&oversized, 64)
            .expect_err("oversized file must be rejected");
        assert_eq!(big_err.kind(), io::ErrorKind::InvalidData);

        // Symlink to regular file is rejected for private prefs/scratch.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = dir.path().join("link.json");
            symlink(&ok_path, &link).unwrap();
            let link_err =
                read_private_regular_utf8_bounded(&link, 64).expect_err("symlink must be rejected");
            assert_eq!(link_err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn read_regular_image_file_bounded_allows_regular_symlinks_and_rejects_dirs_and_oversized() {
        let dir = tempfile::tempdir().expect("tempdir");

        assert_eq!(
            read_regular_image_file_bounded(dir.path(), 64),
            Err(BoundedImageReadError::Unavailable)
        );

        let image = dir.path().join("pic.png");
        fs::write(&image, b"png-bytes").unwrap();
        assert_eq!(
            read_regular_image_file_bounded(&image, 64).unwrap(),
            b"png-bytes"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = dir.path().join("pic-link.png");
            symlink(&image, &link).unwrap();
            assert_eq!(
                read_regular_image_file_bounded(&link, 64).unwrap(),
                b"png-bytes"
            );

            let dir_link = dir.path().join("dir-link.png");
            symlink(dir.path(), &dir_link).unwrap();
            assert_eq!(
                read_regular_image_file_bounded(&dir_link, 64),
                Err(BoundedImageReadError::Unavailable)
            );
        }

        let big = dir.path().join("big.png");
        fs::write(&big, vec![0u8; 65]).unwrap();
        assert_eq!(
            read_regular_image_file_bounded(&big, 64),
            Err(BoundedImageReadError::TooLarge)
        );
    }
}
