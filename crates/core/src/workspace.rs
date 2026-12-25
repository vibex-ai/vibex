use serde::{Deserialize, Serialize};

use crate::ids::{ProjectId, WorkspaceId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    CurrentCheckout,
    VibexWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRecord {
    pub id: ProjectId,
    pub name: String,
    pub root_path: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ProjectRecord {
    /// Whether this row is the project a session with no project of its own
    /// runs in.
    ///
    /// Both authorities keep that project at one fixed path shape: the native
    /// runtime creates it under `std::env::temp_dir()/vibex/sessions`, and the
    /// remote runtime under `<runtime-home>/tmp/vibex/sessions`. The project
    /// row is created from that root, so its trailing components identify it
    /// without a second persisted flag that could drift from the directory the
    /// sessions actually run in — or from rows written before such a flag
    /// existed.
    ///
    /// A project the reader opened at a coincidentally identical path is the
    /// same row: there is nothing else that directory could mean.
    pub fn is_temporary(&self) -> bool {
        is_temporary_session_root(std::path::Path::new(&self.root_path))
    }
}

/// The trailing components of an authority's temporary session root.
pub fn is_temporary_session_root(path: &std::path::Path) -> bool {
    let mut components = path.components().rev();
    matches!(
        components.next(),
        Some(std::path::Component::Normal(name)) if name == "sessions"
    ) && matches!(
        components.next(),
        Some(std::path::Component::Normal(name)) if name == "vibex"
    )
}

/// Returns the calling process's effective Unix user ID.
#[cfg(unix)]
pub fn current_effective_uid() -> u32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: `geteuid` takes no arguments and always succeeds.
        unsafe { libc::geteuid() }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: `geteuid` takes no arguments and always succeeds.
        unsafe { geteuid() }
    }
}

fn reject_symlink_path(path: &std::path::Path, root: &std::path::Path) -> crate::VibexResult<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(crate::VibexError::storage(
            "temporary_workspace_create_failed",
            "temporary session workspace path must not be a symlink",
        )
        .with_diagnostic("path", root.display().to_string())
        .with_diagnostic("symlink", path.display().to_string())),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(crate::VibexError::storage(
            "temporary_workspace_create_failed",
            "failed to inspect temporary session workspace",
        )
        .with_diagnostic("path", root.display().to_string())
        .with_diagnostic("error", error.to_string())),
    }
}

/// Creates and resolves an authority's temporary session root.
///
/// The root lives under the operating system's temporary directory on the
/// native runtime, so a reboot or a `/tmp` sweep removes it while the project
/// and workspace rows that point at it survive in the database. Creating it is
/// therefore part of every path that is about to use it, not just the first
/// session that happens to create the project.
pub fn ensure_temporary_session_root(root: &std::path::Path) -> crate::VibexResult<String> {
    let expected_temp_shape = is_temporary_session_root(root);

    if expected_temp_shape && let Some(parent) = root.parent() {
        reject_symlink_path(parent, root)?;
    }
    reject_symlink_path(root, root)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;

        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(root).map_err(|error| {
            crate::VibexError::storage(
                "temporary_workspace_create_failed",
                "failed to create temporary session workspace",
            )
            .with_diagnostic("path", root.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(root).map_err(|error| {
            crate::VibexError::storage(
                "temporary_workspace_create_failed",
                "failed to create temporary session workspace",
            )
            .with_diagnostic("path", root.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    }

    if expected_temp_shape && let Some(parent) = root.parent() {
        reject_symlink_path(parent, root)?;
    }
    reject_symlink_path(root, root)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

        let euid = current_effective_uid();
        let meta = std::fs::symlink_metadata(root).map_err(|error| {
            crate::VibexError::storage(
                "temporary_workspace_create_failed",
                "failed to verify temporary session workspace",
            )
            .with_diagnostic("path", root.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
            return Err(crate::VibexError::storage(
                "temporary_workspace_create_failed",
                "temporary session workspace must be a user-owned real directory",
            )
            .with_diagnostic("path", root.display().to_string())
            .with_diagnostic("uid", meta.uid().to_string())
            .with_diagnostic("expectedUid", euid.to_string()));
        }
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).map_err(
            |error| {
                crate::VibexError::storage(
                    "temporary_workspace_create_failed",
                    "failed to secure temporary session workspace permissions",
                )
                .with_diagnostic("path", root.display().to_string())
                .with_diagnostic("error", error.to_string())
            },
        )?;

        if expected_temp_shape
            && let Some(parent) = root.parent()
            && let Ok(parent_meta) = std::fs::symlink_metadata(parent)
        {
            if parent_meta.file_type().is_symlink() {
                return Err(crate::VibexError::storage(
                    "temporary_workspace_create_failed",
                    "temporary session workspace parent must not be a symlink",
                )
                .with_diagnostic("path", root.display().to_string())
                .with_diagnostic("symlink", parent.display().to_string()));
            }
            if parent_meta.is_dir() && parent_meta.uid() == euid {
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).map_err(
                    |error| {
                        crate::VibexError::storage(
                            "temporary_workspace_create_failed",
                            "failed to secure temporary session workspace parent permissions",
                        )
                        .with_diagnostic("path", parent.display().to_string())
                        .with_diagnostic("error", error.to_string())
                    },
                )?;
            }
        }
    }

    let canonical = root
        .canonicalize()
        .map(simplify_windows_verbatim_path)
        .map_err(|error| {
            crate::VibexError::storage(
                "temporary_workspace_canonicalize_failed",
                "failed to resolve temporary session workspace",
            )
            .with_diagnostic("path", root.display().to_string())
            .with_diagnostic("error", error.to_string())
        })?;
    if expected_temp_shape && !is_temporary_session_root(&canonical) {
        return Err(crate::VibexError::storage(
            "temporary_workspace_canonicalize_failed",
            "resolved temporary session workspace escaped the expected vibex/sessions path",
        )
        .with_diagnostic("path", root.display().to_string())
        .with_diagnostic("canonicalPath", canonical.display().to_string()));
    }
    Ok(canonical.to_string_lossy().into_owned())
}

/// Strips the Windows `\\?\` (and `\\?\UNC\`) verbatim prefix from a
/// canonicalized path whenever the simplified Win32 path is unambiguous and
/// below the legacy `MAX_PATH` threshold.
///
/// `std::fs::canonicalize` always emits verbatim paths on Windows, which break
/// external runtimes such as Node.js / libuv (`fs.realpath("\\\\?\\C:\\")`
/// fails with `EISDIR: illegal operation on a directory, realpath 'C:'`).
/// Keeping the verbatim prefix only when it is actually required (long paths,
/// device namespaces, reserved DOS names, or trailing dots/spaces) preserves
/// full Windows compatibility without breaking ACP adapters or display paths.
pub fn simplify_windows_verbatim_path(path: std::path::PathBuf) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        if let Some(simplified) = path.to_str().and_then(simplify_windows_verbatim_str) {
            return std::path::PathBuf::from(simplified);
        }
    }
    path
}

#[cfg(any(windows, test))]
fn simplify_windows_verbatim_str(raw: &str) -> Option<String> {
    // Leave room for child paths (such as `\.git`) below the 260-char Win32
    // legacy MAX_PATH ceiling.
    const MAX_SIMPLIFIED_UTF16_UNITS: usize = 248;

    let body = raw.strip_prefix(r"\\?\")?;
    let (candidate, components_tail) = if let Some(unc) = body.strip_prefix(r"UNC\") {
        let mut parts = unc.split('\\');
        let server = parts.next().filter(|segment| !segment.is_empty())?;
        let share = parts.next().filter(|segment| !segment.is_empty())?;
        let rest_offset = server.len() + 1 + share.len();
        let tail = unc.get(rest_offset..).unwrap_or("");
        (format!(r"\\{unc}"), tail)
    } else {
        let bytes = body.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || bytes[2] != b'\\'
        {
            return None;
        }
        (body.to_string(), &body[3..])
    };

    if candidate.encode_utf16().count() >= MAX_SIMPLIFIED_UTF16_UNITS
        || candidate.contains('/')
        || candidate.contains('\0')
    {
        return None;
    }

    for segment in components_tail.split('\\') {
        if segment.is_empty() {
            continue;
        }
        if matches!(segment, "." | "..")
            || segment.ends_with('.')
            || segment.ends_with(' ')
            || is_windows_reserved_device_name(segment)
        {
            return None;
        }
    }

    Some(candidate)
}

#[cfg(any(windows, test))]
fn is_windows_reserved_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Recreates the authority's temporary session root when a persisted row
/// outlived it.
///
/// Only the temporary root is recreated. A reader's own project directory that
/// disappeared is missing because the reader moved or deleted it, and silently
/// recreating an empty directory in its place would hide that — an Agent would
/// start in an empty folder instead of reporting the real problem.
///
/// Returns whether the directory had to be created.
pub fn restore_temporary_session_root(root: &str) -> crate::VibexResult<bool> {
    let path = std::path::Path::new(root);
    if !is_temporary_session_root(path) || path.is_dir() {
        return Ok(false);
    }
    ensure_temporary_session_root(path)?;
    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRecord {
    pub id: WorkspaceId,
    pub project_id: ProjectId,
    pub root_path: String,
    pub mode: WorkspaceMode,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenWorkspaceRequest {
    pub root_path: String,
    pub mode: Option<WorkspaceMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameProjectRequest {
    pub project_id: ProjectId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceAggregateStatus {
    pub agent_running: bool,
    pub terminal_running: bool,
    pub pending_permission: bool,
    pub git_dirty: bool,
    pub sync_disconnected: bool,
}

impl WorkspaceAggregateStatus {
    pub fn empty() -> Self {
        Self {
            agent_running: false,
            terminal_running: false,
            pending_permission: false,
            git_dirty: false,
            sync_disconnected: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectWorkspaceSummary {
    pub project: ProjectRecord,
    pub workspace: WorkspaceRecord,
    pub aggregate_status: WorkspaceAggregateStatus,
    pub git_branch: Option<String>,
    pub git_dirty: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(root: &str) -> ProjectRecord {
        ProjectRecord {
            id: ProjectId::new(),
            name: "sessions".into(),
            root_path: root.into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn only_the_authority_temporary_root_is_temporary() {
        assert!(project("/tmp/vibex/sessions").is_temporary());
        assert!(project("/var/lib/vibex/tmp/vibex/sessions").is_temporary());
        assert!(project("/tmp/vibex/sessions/").is_temporary());

        // A project the reader happens to call `sessions` is an ordinary
        // project: the name alone is not what makes a row temporary.
        assert!(!project("/home/reader/sessions").is_temporary());
        assert!(!project("/tmp/vibex/sessions-2024").is_temporary());
        assert!(!project("/tmp/vibex").is_temporary());
        assert!(!project("/tmp/other/sessions").is_temporary());
        assert!(!project("").is_temporary());
    }

    /// A `/tmp` sweep removes the temporary root while its rows survive. Every
    /// path that is about to start an Agent there has to put it back.
    #[test]
    fn a_missing_temporary_root_is_recreated() {
        let parent = std::env::temp_dir().join(format!(
            "vibex-temp-root-{}",
            crate::RequestId::new().as_str()
        ));
        let root = parent.join("vibex").join("sessions");
        let root_text = root.to_string_lossy().into_owned();
        assert!(!root.exists());

        assert!(restore_temporary_session_root(&root_text).unwrap());
        assert!(root.is_dir());
        // A second call finds the directory and touches nothing.
        assert!(!restore_temporary_session_root(&root_text).unwrap());

        let _ = std::fs::remove_dir_all(&parent);
    }

    /// A vanished reader project is not recreated: an empty directory under the
    /// reader's home would start the Agent somewhere the reader never chose.
    #[test]
    fn a_missing_project_directory_is_reported_not_recreated() {
        let root = std::env::temp_dir().join(format!(
            "vibex-reader-project-{}",
            crate::RequestId::new().as_str()
        ));
        let root_text = root.to_string_lossy().into_owned();

        assert!(!restore_temporary_session_root(&root_text).unwrap());
        assert!(!root.exists());
    }

    #[test]
    fn simplify_windows_verbatim_str_strips_ordinary_drive_and_unc_paths() {
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\C:\").as_deref(),
            Some(r"C:\")
        );
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\C:\project").as_deref(),
            Some(r"C:\project")
        );
        assert_eq!(
            simplify_windows_verbatim_str(
                r"\\?\C:\Users\Administrator\AppData\Local\Temp\vibex\sessions"
            )
            .as_deref(),
            Some(r"C:\Users\Administrator\AppData\Local\Temp\vibex\sessions")
        );
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\UNC\server\share\repo").as_deref(),
            Some(r"\\server\share\repo")
        );
    }

    #[test]
    fn simplify_windows_verbatim_str_preserves_verbatim_paths_that_require_it() {
        // Non-verbatim or POSIX paths are untouched.
        assert_eq!(simplify_windows_verbatim_str(r"C:\project"), None);
        assert_eq!(simplify_windows_verbatim_str("/tmp/vibex/sessions"), None);

        // Volume GUID / device namespaces must stay verbatim.
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\Volume{12345678-1234-1234-1234-1234567890ab}\"),
            None
        );

        // Paths near or beyond MAX_PATH must stay verbatim.
        let long_path = format!(r"\\?\C:\{}", "a".repeat(250));
        assert_eq!(simplify_windows_verbatim_str(&long_path), None);

        // Reserved DOS device names, dot segments, and trailing spaces/dots must stay verbatim.
        assert_eq!(simplify_windows_verbatim_str(r"\\?\C:\project\CON"), None);
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\C:\project\nul.txt"),
            None
        );
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\C:\project\trailing."),
            None
        );
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\C:\project\trailing "),
            None
        );
        assert_eq!(
            simplify_windows_verbatim_str(r"\\?\C:\project\..\other"),
            None
        );
        assert_eq!(simplify_windows_verbatim_str(r"\\?\C:\project/mixed"), None);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_temporary_session_root_enforces_0700_and_preserves_shape() {
        use std::os::unix::fs::PermissionsExt as _;

        let parent = std::env::temp_dir().join(format!(
            "vibex-temp-perms-{}",
            crate::RequestId::new().as_str()
        ));
        let vibex_dir = parent.join("vibex");
        let sessions_dir = vibex_dir.join("sessions");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        std::fs::set_permissions(&vibex_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&sessions_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let resolved = ensure_temporary_session_root(&sessions_dir).unwrap();
        assert!(
            is_temporary_session_root(std::path::Path::new(&resolved)),
            "resolved root must remain a temporary session root: {resolved}"
        );
        assert_eq!(
            std::fs::symlink_metadata(&sessions_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::symlink_metadata(&vibex_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let _ = std::fs::remove_dir_all(&parent);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_temporary_session_root_rejects_symlinks_and_foreign_uid() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir().join(format!(
            "vibex-temp-symlink-{}",
            crate::RequestId::new().as_str()
        ));
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();

        // 1. Direct symlink at .../vibex/sessions is rejected.
        let direct_parent = base.join("direct").join("vibex");
        std::fs::create_dir_all(&direct_parent).unwrap();
        let direct_root = direct_parent.join("sessions");
        symlink(&outside, &direct_root).unwrap();
        let err = ensure_temporary_session_root(&direct_root).unwrap_err();
        assert_eq!(err.code, "temporary_workspace_create_failed");

        // 2. Symlinked "vibex" parent redirecting outside .../vibex/sessions is rejected.
        let redirected_holder = base.join("redirect");
        std::fs::create_dir_all(&redirected_holder).unwrap();
        let symlinked_vibex = redirected_holder.join("vibex");
        symlink(&outside, &symlinked_vibex).unwrap();
        let redirected_root = symlinked_vibex.join("sessions");
        let err = ensure_temporary_session_root(&redirected_root).unwrap_err();
        assert_eq!(err.code, "temporary_workspace_create_failed");
        assert!(
            !outside.join("sessions").exists(),
            "must not create sessions inside symlink target"
        );

        // 3. Foreign-UID directory is rejected when running as non-root.
        if current_effective_uid() != 0 {
            let err = ensure_temporary_session_root(std::path::Path::new("/")).unwrap_err();
            assert_eq!(err.code, "temporary_workspace_create_failed");
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
