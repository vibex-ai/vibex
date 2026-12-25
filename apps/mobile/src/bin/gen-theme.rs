//! Regenerates `theme.json` from the shared design token source.
//!
//! ```sh
//! cargo run -p vibex-mobile --bin gen-theme
//! ```

use std::{
    fs::{self, OpenOptions},
    io::{self, Write as _},
    path::Path,
    process::ExitCode,
    sync::atomic::{AtomicU64, Ordering},
};

use vibex_mobile::theme_gen::{self, THEME_FILE, TOKEN_SOURCE};

const MAX_TEMP_ATTEMPTS: usize = 64;
static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn main() -> ExitCode {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = manifest.join(TOKEN_SOURCE);
    let target = manifest.join(THEME_FILE);

    let tokens = match fs::read_to_string(&source) {
        Ok(tokens) => tokens,
        Err(error) => {
            eprintln!("read {}: {error}", source.display());
            return ExitCode::FAILURE;
        }
    };
    let theme = match theme_gen::generate(&tokens) {
        Ok(theme) => theme,
        Err(error) => {
            eprintln!("generate {}: {error}", source.display());
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = write_theme_atomic(&target, theme.as_bytes()) {
        eprintln!("write {}: {error}", target.display());
        return ExitCode::FAILURE;
    }
    println!("wrote {}", target.display());
    ExitCode::SUCCESS
}

/// Writes `contents` atomically into `target` via a unique `create_new` sibling
/// temporary file + `sync_all` + `rename`, preserving existing regular-file
/// permissions (or defaulting to `0o644` on Unix) and cleaning up on failure.
fn write_theme_atomic(target: &Path, contents: &[u8]) -> io::Result<()> {
    write_theme_atomic_with_seq(target, contents, &NEXT_TEMP_SEQ)
}

fn write_theme_atomic_with_seq(
    target: &Path,
    contents: &[u8],
    seq_counter: &AtomicU64,
) -> io::Result<()> {
    let parent = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if parent != Path::new(".") {
        fs::create_dir_all(parent)?;
    }

    #[cfg(unix)]
    let target_mode = {
        use std::os::unix::fs::PermissionsExt as _;
        fs::symlink_metadata(target)
            .ok()
            .filter(|meta| meta.file_type().is_file())
            .map(|meta| meta.permissions().mode() & 0o777)
            .unwrap_or(0o644)
    };

    let base_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("theme.json");
    let pid = std::process::id();

    let mut opened = None;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
        let tmp_path = parent.join(format!(".{base_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(target_mode);
        }
        match options.open(&tmp_path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(target_mode))
                    {
                        drop(file);
                        let _ = fs::remove_file(&tmp_path);
                        return Err(err);
                    }
                }
                opened = Some((tmp_path, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    let Some((tmp_path, mut file)) = opened else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate unique temporary file for atomic theme write",
        ));
    };

    let write_result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = rename_replacing(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn rename_replacing(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_entries(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect()
    }

    #[test]
    fn write_theme_atomic_preserves_permissions_skips_symlinks_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("theme.json");

        // Fresh write defaults to 0644 on Unix and leaves no sibling temp files.
        write_theme_atomic(&target, b"{\"v\":1}\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":1}\n");
        assert!(tmp_entries(dir.path()).is_empty());

        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};

            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o644
            );

            // Preserve existing regular file permissions when overwriting.
            fs::set_permissions(&target, fs::Permissions::from_mode(0o664)).unwrap();
            let victim = dir.path().join("victim.txt");
            fs::write(&victim, b"keep").unwrap();
            let pid = std::process::id();
            let colliding_symlink = dir.path().join(format!(".theme.json.tmp.{pid}.10"));
            symlink(&victim, &colliding_symlink).unwrap();

            let seq = AtomicU64::new(10);
            write_theme_atomic_with_seq(&target, b"{\"v\":2}\n", &seq).unwrap();
            assert_eq!(fs::read(&target).unwrap(), b"{\"v\":2}\n");
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o664,
                "existing theme.json permissions must be preserved"
            );
            assert_eq!(
                fs::read(&victim).unwrap(),
                b"keep",
                "create_new must skip colliding symlink temp paths"
            );
            assert_eq!(seq.load(Ordering::Relaxed), 12);
            fs::remove_file(&colliding_symlink).unwrap();
        }

        // Rename failure (target is a directory) cleans up its temporary file.
        let blocking_dir = dir.path().join("blocking-dir");
        fs::create_dir_all(&blocking_dir).unwrap();
        assert!(write_theme_atomic(&blocking_dir, b"{}").is_err());
        assert!(
            tmp_entries(dir.path()).is_empty(),
            "failed rename must remove its sibling temp file"
        );
    }
}
