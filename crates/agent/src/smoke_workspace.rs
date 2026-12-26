use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use vibex_core::{RequestId, VibexError, VibexResult};

pub const AGENT_SMOKE_WORKSPACE_ENV: &str = "VIBEX_AGENT_SMOKE_WORKSPACE";
pub const AGENT_SMOKE_FORBIDDEN_ROOT_ENV: &str = "VIBEX_AGENT_SMOKE_FORBIDDEN_ROOT";

/// This crate's directory as of the build that produced the guard. Used to
/// locate the checkout that owns the running binary.
const CRATE_MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");

/// Development tree that real Agent smoke workspaces must stay outside of.
///
/// Defaults to the parent of the repository checkout that produced this build,
/// so a smoke provider can never write into the checkout or a sibling working
/// copy. `VIBEX_AGENT_SMOKE_FORBIDDEN_ROOT` overrides it with an absolute path;
/// an empty or relative override is ignored in favor of the default.
pub fn forbidden_agent_smoke_root() -> PathBuf {
    match std::env::var(AGENT_SMOKE_FORBIDDEN_ROOT_ENV) {
        Ok(value) => {
            let candidate = PathBuf::from(value.trim());
            if candidate.is_absolute() {
                candidate
            } else {
                default_forbidden_agent_smoke_root()
            }
        }
        Err(_) => default_forbidden_agent_smoke_root(),
    }
}

fn default_forbidden_agent_smoke_root() -> PathBuf {
    let manifest_dir = Path::new(CRATE_MANIFEST_DIR);
    // `<checkout>/crates/agent` -> `<checkout>`
    let checkout = manifest_dir.ancestors().nth(2).unwrap_or(manifest_dir);
    match checkout.parent() {
        // Guard the whole development tree the checkout lives in.
        Some(parent) if parent.parent().is_some() => parent.to_path_buf(),
        // The checkout sits directly under the filesystem root: guard only the
        // checkout instead of forbidding every path on the machine.
        _ => checkout.to_path_buf(),
    }
}

pub fn resolve_agent_smoke_workspace(provider: &str, smoke_kind: &str) -> VibexResult<PathBuf> {
    let raw = match std::env::var(AGENT_SMOKE_WORKSPACE_ENV) {
        Ok(value) => {
            if value.trim().is_empty() {
                return Err(VibexError::validation(
                    "agent_smoke_workspace_empty",
                    "agent smoke workspace override must not be empty",
                ));
            }
            PathBuf::from(value)
        }
        Err(std::env::VarError::NotPresent) => default_agent_smoke_workspace(provider, smoke_kind),
        Err(err) => {
            return Err(VibexError::validation(
                "agent_smoke_workspace_invalid",
                "agent smoke workspace override is not valid Unicode",
            )
            .with_diagnostic("error", err.to_string()));
        }
    };

    prepare_agent_smoke_workspace(raw)
}

fn ensure_private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing symlink or non-directory path: {}", path.display()),
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            builder.mode(0o700);
            builder.create(path)?;
            let meta = fs::symlink_metadata(path)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing symlink or non-directory path: {}", path.display()),
                ));
            }
        }
        Err(err) => return Err(err),
    }

    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;

    Ok(())
}

fn prepare_agent_smoke_workspace(raw: PathBuf) -> VibexResult<PathBuf> {
    if !raw.is_absolute() {
        return Err(VibexError::validation(
            "agent_smoke_workspace_relative",
            "agent smoke workspace override must be an absolute path",
        )
        .with_diagnostic("path", raw.display().to_string()));
    }

    reject_forbidden_agent_smoke_workspace(&raw)?;

    if let Ok(meta) = fs::symlink_metadata(&raw)
        && (meta.file_type().is_symlink() || !meta.is_dir())
    {
        return Err(VibexError::storage(
            "agent_smoke_workspace_create_failed",
            "refusing symlink or non-directory agent smoke workspace",
        )
        .with_diagnostic("path", raw.display().to_string()));
    }

    if let Some(parent) = raw.parent()
        && parent.file_name().and_then(|name| name.to_str()) == Some("vibex-agent-smoke-workspaces")
    {
        ensure_private_directory(parent).map_err(|err| {
            VibexError::storage(
                "agent_smoke_workspace_create_failed",
                "failed to create agent smoke workspace root",
            )
            .with_diagnostic("path", parent.display().to_string())
            .with_diagnostic("error", err.to_string())
        })?;
    }

    ensure_private_directory(&raw).map_err(|err| {
        VibexError::storage(
            "agent_smoke_workspace_create_failed",
            "failed to create agent smoke workspace",
        )
        .with_diagnostic("path", raw.display().to_string())
        .with_diagnostic("error", err.to_string())
    })?;
    let canonical = raw.canonicalize().map_err(|err| {
        VibexError::storage(
            "agent_smoke_workspace_canonicalize_failed",
            "failed to resolve agent smoke workspace",
        )
        .with_diagnostic("path", raw.display().to_string())
        .with_diagnostic("error", err.to_string())
    })?;
    reject_forbidden_agent_smoke_workspace(&canonical)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&canonical, fs::Permissions::from_mode(0o700)).map_err(|err| {
            VibexError::storage(
                "agent_smoke_workspace_create_failed",
                "failed to restrict agent smoke workspace permissions",
            )
            .with_diagnostic("path", canonical.display().to_string())
            .with_diagnostic("error", err.to_string())
        })?;
    }
    write_fixture(&canonical)?;
    Ok(canonical)
}

fn is_inside_forbidden_root(path: &Path, forbidden: &Path) -> bool {
    path == forbidden || path.starts_with(forbidden)
}

pub fn reject_forbidden_agent_smoke_workspace(path: &Path) -> VibexResult<()> {
    let forbidden = forbidden_agent_smoke_root();
    if is_inside_forbidden_root(path, &forbidden) {
        return Err(VibexError::validation(
            "agent_smoke_workspace_forbidden",
            "real Agent smoke workspaces must stay outside the Vibex development root",
        )
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("forbiddenRoot", forbidden.display().to_string()));
    }
    Ok(())
}

fn non_empty_absolute_path(value: OsString) -> Option<PathBuf> {
    if value.is_empty() {
        return None;
    }
    if let Some(text) = value.to_str()
        && text.trim().is_empty()
    {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn default_smoke_temp_base_from(
    tmpdir_env: Option<OsString>,
    home_env: Option<OsString>,
    fallback_temp: PathBuf,
    forbidden_root: &Path,
) -> PathBuf {
    let mut candidates = Vec::with_capacity(3);
    if let Some(dir) = tmpdir_env.and_then(non_empty_absolute_path) {
        candidates.push(dir);
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_path) {
        candidates.push(home.join("tmp"));
    }
    candidates.push(fallback_temp.clone());

    for candidate in candidates {
        let workspaces_root = candidate.join("vibex-agent-smoke-workspaces");
        if !is_inside_forbidden_root(&workspaces_root, forbidden_root) {
            return candidate;
        }
    }
    fallback_temp
}

fn default_smoke_temp_base() -> PathBuf {
    let forbidden = forbidden_agent_smoke_root();
    default_smoke_temp_base_from(
        std::env::var_os("TMPDIR"),
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")),
        std::env::temp_dir(),
        &forbidden,
    )
}

fn default_agent_smoke_workspace(provider: &str, smoke_kind: &str) -> PathBuf {
    default_smoke_temp_base()
        .join("vibex-agent-smoke-workspaces")
        .join(format!(
            "{}-{}-{}",
            safe_segment(provider),
            safe_segment(smoke_kind),
            RequestId::new().as_str()
        ))
}

fn reject_symlink_or_non_regular_target(target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "refusing symlink or non-regular fixture path: {}",
                target.display()
            ),
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn rename_replacing_regular(from: &Path, to: &Path) -> io::Result<()> {
    reject_symlink_or_non_regular_target(to)?;
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to)
                .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(err) => Err(err),
    }
}

fn write_fixture_file_atomic(target: &Path, content: &[u8]) -> io::Result<()> {
    let Some(file_name) = target.file_name().filter(|name| !name.is_empty()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "fixture path must include a file name",
        ));
    };
    reject_symlink_or_non_regular_target(target)?;

    let pid = std::process::id();
    let mut opened = None;
    for _ in 0..16 {
        let mut tmp_name = OsString::from(".");
        tmp_name.push(file_name);
        tmp_name.push(format!(".tmp.{pid}.{}", RequestId::new().as_str()));
        let tmp_path = target.with_file_name(tmp_name);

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
                    if let Err(err) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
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
            "could not allocate unique temporary file for fixture write",
        ));
    };

    let write_result = file.write_all(content).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = rename_replacing_regular(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

fn write_fixture(path: &Path) -> VibexResult<()> {
    let src = path.join("src");
    ensure_private_directory(&src).map_err(|err| {
        VibexError::storage(
            "agent_smoke_fixture_create_failed",
            "failed to create agent smoke fixture directory",
        )
        .with_diagnostic("path", src.display().to_string())
        .with_diagnostic("error", err.to_string())
    })?;
    write_fixture_file_atomic(
        &path.join("README.md"),
        b"# Vibex Agent Smoke Fixture\n\nThis disposable workspace is safe for real provider smoke tests.\n",
    )
    .map_err(|err| {
        VibexError::storage(
            "agent_smoke_fixture_write_failed",
            "failed to write agent smoke fixture README",
        )
        .with_diagnostic("path", path.display().to_string())
        .with_diagnostic("error", err.to_string())
    })?;
    write_fixture_file_atomic(
        &src.join("main.txt"),
        b"vibex agent smoke fixture\nNo production repository files live here.\n",
    )
    .map_err(|err| {
        VibexError::storage(
            "agent_smoke_fixture_write_failed",
            "failed to write agent smoke fixture file",
        )
        .with_diagnostic("path", src.display().to_string())
        .with_diagnostic("error", err.to_string())
    })?;
    Ok(())
}

fn safe_segment(value: &str) -> String {
    let segment: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    if segment.is_empty() {
        "smoke".to_string()
    } else {
        segment
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_forbidden_root_covers_the_repository_checkout() {
        let root = default_forbidden_agent_smoke_root();
        assert!(root.is_absolute());
        assert!(Path::new(CRATE_MANIFEST_DIR).starts_with(&root));
        assert!(root.parent().is_some());
    }

    #[test]
    fn rejects_the_development_root_itself() {
        let err =
            reject_forbidden_agent_smoke_workspace(&forbidden_agent_smoke_root()).unwrap_err();
        assert_eq!(err.code, "agent_smoke_workspace_forbidden");
    }

    #[test]
    fn rejects_paths_inside_the_development_root() {
        let inside = forbidden_agent_smoke_root().join("vibex");
        let err = reject_forbidden_agent_smoke_workspace(&inside).unwrap_err();
        assert_eq!(err.code, "agent_smoke_workspace_forbidden");
    }

    #[test]
    fn rejects_forbidden_override_before_creating_workspace() {
        let inside = forbidden_agent_smoke_root().join("smoke-fixture");
        let err = prepare_agent_smoke_workspace(inside.clone()).unwrap_err();
        assert_eq!(err.code, "agent_smoke_workspace_forbidden");
        assert!(
            !inside.exists(),
            "rejection must happen before creating dirs"
        );
    }

    #[test]
    fn creates_default_workspace_outside_forbidden_root() {
        let path = resolve_agent_smoke_workspace("codex", "unit").unwrap();
        assert!(!path.starts_with(forbidden_agent_smoke_root()));
        assert!(path.join("README.md").is_file());
        assert!(path.join("src/main.txt").is_file());
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn rejects_empty_segment_with_safe_default() {
        let path = default_agent_smoke_workspace("", "");
        let value = path.to_string_lossy();
        assert!(value.contains("smoke-smoke-request_"));
    }

    #[test]
    fn default_smoke_temp_base_prefers_tmpdir_then_home_tmp_outside_forbidden_root() {
        let abs = |rel: &str| {
            if cfg!(windows) {
                PathBuf::from(format!(r"C:\{}", rel.replace('/', "\\")))
            } else {
                PathBuf::from(format!("/{rel}"))
            }
        };
        let forbidden = abs("dev-tree/vibex-root");
        let fallback = abs("system-tmp");
        let custom_tmpdir = abs("custom/tmpdir");
        let home_alice = abs("home/alice");
        let home_alice_tmp = home_alice.join("tmp");

        // 1. Prefers TMPDIR when non-empty, absolute, and outside forbidden root.
        let chosen_tmpdir = default_smoke_temp_base_from(
            Some(custom_tmpdir.as_os_str().to_os_string()),
            Some(home_alice.as_os_str().to_os_string()),
            fallback.clone(),
            &forbidden,
        );
        assert_eq!(chosen_tmpdir, custom_tmpdir);

        // 2. Falls back to $HOME/tmp when TMPDIR is absent, blank, or relative.
        let chosen_home = default_smoke_temp_base_from(
            Some(OsString::from("relative/tmp")),
            Some(home_alice.as_os_str().to_os_string()),
            fallback.clone(),
            &forbidden,
        );
        assert_eq!(chosen_home, home_alice_tmp);

        // 3. Skips $HOME/tmp when it falls inside forbidden_root and falls back to temp_dir.
        let home_forbidden = home_alice.clone();
        let chosen_fallback = default_smoke_temp_base_from(
            None,
            Some(home_alice.as_os_str().to_os_string()),
            fallback.clone(),
            &home_forbidden,
        );
        assert_eq!(chosen_fallback, fallback);

        // 4. Skips TMPDIR inside forbidden_root and picks $HOME/tmp outside it.
        let forbidden_tmpdir = forbidden.join("tmp");
        let chosen_home_when_tmpdir_forbidden = default_smoke_temp_base_from(
            Some(forbidden_tmpdir.as_os_str().to_os_string()),
            Some(home_alice.as_os_str().to_os_string()),
            fallback,
            &forbidden,
        );
        assert_eq!(chosen_home_when_tmpdir_forbidden, home_alice_tmp);
    }

    #[cfg(unix)]
    #[test]
    fn prepares_workspace_with_0700_dirs_and_0600_fixtures_and_rejects_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let base = tempfile::tempdir().expect("tempdir");
        let workspaces_root = base.path().join("vibex-agent-smoke-workspaces");
        let ws = workspaces_root.join("codex-unit-1");

        let prepared = prepare_agent_smoke_workspace(ws.clone()).expect("prepare workspace");
        assert_eq!(
            fs::symlink_metadata(&workspaces_root)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "vibex-agent-smoke-workspaces parent must be 0700"
        );
        assert_eq!(
            fs::symlink_metadata(&prepared)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "workspace dir must be 0700"
        );
        assert_eq!(
            fs::symlink_metadata(prepared.join("src"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "workspace src dir must be 0700"
        );
        for file in [prepared.join("README.md"), prepared.join("src/main.txt")] {
            let mode = fs::symlink_metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "fixture {} must be 0600", file.display());
        }
        // Verify no stray .tmp. files were left behind.
        for dir in [&prepared, &prepared.join("src")] {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                assert!(!name.contains(".tmp."), "stray temp file left: {name}");
            }
        }

        // Symlink at workspace path must be rejected.
        let outside = base.path().join("outside-dir");
        fs::create_dir(&outside).unwrap();
        let ws_link = base.path().join("ws-symlink");
        symlink(&outside, &ws_link).unwrap();
        let err = prepare_agent_smoke_workspace(ws_link).unwrap_err();
        assert_eq!(err.code, "agent_smoke_workspace_create_failed");

        // Symlink at README.md must fail with agent_smoke_fixture_write_failed
        // and leave the symlink target untouched.
        let victim = base.path().join("victim.txt");
        fs::write(&victim, b"do-not-overwrite").unwrap();
        let ws2 = base.path().join("ws-fixture-symlink");
        fs::create_dir(&ws2).unwrap();
        symlink(&victim, ws2.join("README.md")).unwrap();
        let err = write_fixture(&ws2).unwrap_err();
        assert_eq!(err.code, "agent_smoke_fixture_write_failed");
        assert_eq!(
            fs::read(&victim).unwrap(),
            b"do-not-overwrite",
            "victim file must not be modified through symlink"
        );

        // Symlink at src/ must fail with agent_smoke_fixture_create_failed.
        let ws3 = base.path().join("ws-src-symlink");
        fs::create_dir(&ws3).unwrap();
        symlink(&outside, ws3.join("src")).unwrap();
        let err = write_fixture(&ws3).unwrap_err();
        assert_eq!(err.code, "agent_smoke_fixture_create_failed");

        // Symlink at src/main.txt must fail with agent_smoke_fixture_write_failed.
        let ws4 = base.path().join("ws-main-symlink");
        fs::create_dir_all(ws4.join("src")).unwrap();
        symlink(&victim, ws4.join("src/main.txt")).unwrap();
        let err = write_fixture(&ws4).unwrap_err();
        assert_eq!(err.code, "agent_smoke_fixture_write_failed");
        assert_eq!(fs::read(&victim).unwrap(), b"do-not-overwrite");
    }
}
