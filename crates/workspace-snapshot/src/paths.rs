//! Manifest path safety: relative-path validation, per-OS representability,
//! and case / normalization collision checks.

use std::borrow::Cow;
use std::collections::HashMap;

use icu_normalizer::ComposingNormalizerBorrowed;
use vibex_core::workspace_snapshot::WorkspaceSnapshotManifest;
use vibex_core::{VibexError, VibexResult};

/// Operating system a snapshot is restored onto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    MacOs,
    Linux,
}

impl TargetOs {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
        }
    }

    /// Default filesystems on Windows (NTFS) and macOS (APFS) are
    /// case-insensitive.
    pub const fn case_insensitive(self) -> bool {
        matches!(self, Self::Windows | Self::MacOs)
    }
}

/// Returns the NFC form of `value`.
pub fn nfc_normalize(value: &str) -> Cow<'_, str> {
    ComposingNormalizerBorrowed::new_nfc().normalize(value)
}

fn invalid_path(path: &str, reason: &'static str) -> VibexError {
    VibexError::validation(
        "snapshot_path_invalid",
        "workspace snapshot path is not a safe relative path",
    )
    .with_diagnostic("path", path.to_string())
    .with_diagnostic("reason", reason)
}

/// Code points HFS+ ignores when comparing names (git's `is_hfs_dotgit`).
fn is_hfs_ignorable(ch: char) -> bool {
    matches!(
        ch,
        '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}'
    )
}

/// Whether `segment` names a git directory on some filesystem: `.git`
/// case-insensitively, including the forms NTFS and HFS+ resolve to it —
/// trailing dots/spaces (`.git.`, `.git `), an alternate data stream suffix
/// (`.git::$INDEX_ALLOCATION`), the 8.3 short name (`GIT~1`) and ignorable
/// code points (`.g\u{200c}it`). Restoring such a path would let a manifest
/// write `.git/config` or hooks and run commands during restore.
pub(crate) fn is_git_dir_segment(segment: &str) -> bool {
    let name: String = segment
        .chars()
        .filter(|ch| !is_hfs_ignorable(*ch))
        .collect();
    let name = name.split(':').next().unwrap_or_default();
    let name = name.trim_end_matches(['.', ' ']);
    if name.eq_ignore_ascii_case(".git") {
        return true;
    }
    name.get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("git~"))
        && name.len() > 4
        && name[4..].bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether any segment of the `/`-separated `path` names a git directory.
pub(crate) fn is_git_path(path: &str) -> bool {
    path.split('/').any(is_git_dir_segment)
}

/// Rejects absolute paths, `..`/`.`/empty segments, `.git` segments (see
/// [`is_git_dir_segment`]), NUL, backslash-free drive prefixes and non-NFC
/// paths. Manifest paths are `/`-separated.
pub fn validate_relative_path(path: &str) -> VibexResult<()> {
    if path.is_empty() {
        return Err(invalid_path(path, "empty"));
    }
    if path.contains('\0') {
        return Err(invalid_path(path, "nul"));
    }
    if path.starts_with('/') {
        return Err(invalid_path(path, "absolute"));
    }
    let first = path.split('/').next().unwrap_or_default();
    let bytes = first.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(invalid_path(path, "absolute"));
    }
    if path.starts_with("\\\\") {
        return Err(invalid_path(path, "absolute"));
    }
    for segment in path.split('/') {
        match segment {
            "" => return Err(invalid_path(path, "empty_segment")),
            "." | ".." => return Err(invalid_path(path, "dot_segment")),
            _ if is_git_dir_segment(segment) => return Err(invalid_path(path, "git_dir")),
            _ => {}
        }
    }
    if nfc_normalize(path) != path {
        return Err(invalid_path(path, "not_nfc"));
    }
    Ok(())
}

const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn unrepresentable(path: &str, os: TargetOs, reason: &'static str) -> VibexError {
    VibexError::validation(
        "snapshot_path_unrepresentable",
        "workspace snapshot path cannot be created on the target operating system",
    )
    .with_diagnostic("path", path.to_string())
    .with_diagnostic("target_os", os.as_str())
    .with_diagnostic("reason", reason)
}

/// Rejects names the target OS cannot store: on Windows `< > : " | ? * \`,
/// control characters, trailing dots/spaces and reserved device names (with
/// or without an extension). Long paths are fine: Rust's standard library
/// switches to verbatim (`\\?\`) paths internally once a path exceeds
/// `MAX_PATH`, and git runs with `core.longpaths`.
pub fn validate_representable(path: &str, os: TargetOs) -> VibexResult<()> {
    if os != TargetOs::Windows {
        return Ok(());
    }
    for segment in path.split('/') {
        if segment
            .chars()
            .any(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\'))
        {
            return Err(unrepresentable(path, os, "invalid_character"));
        }
        if segment.chars().any(|ch| (ch as u32) < 0x20) {
            return Err(unrepresentable(path, os, "control_character"));
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(unrepresentable(path, os, "trailing_dot_or_space"));
        }
        let stem = segment
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ');
        if WINDOWS_RESERVED_NAMES
            .iter()
            .any(|reserved| reserved.eq_ignore_ascii_case(stem))
        {
            return Err(unrepresentable(path, os, "reserved_name"));
        }
    }
    Ok(())
}

fn collision_key(path: &str, os: TargetOs) -> String {
    let normalized = nfc_normalize(path);
    if os.case_insensitive() {
        normalized.to_lowercase()
    } else {
        normalized.into_owned()
    }
}

/// Validates every overlay and deletion path of `manifest` for `os`:
/// relative-path safety, representability, duplicate paths after case
/// folding (case-insensitive targets) or normalization, and a file that would
/// also have to be a directory.
pub fn validate_manifest_paths(
    manifest: &WorkspaceSnapshotManifest,
    os: TargetOs,
) -> VibexResult<()> {
    for root in &manifest.files {
        let mut seen: HashMap<String, &str> = HashMap::new();
        for entry in &root.entries {
            let path = entry.rel_path.as_str();
            validate_relative_path(path)?;
            validate_representable(path, os)?;
            if let Some(link_target) = entry.link_target.as_deref()
                && link_target.contains('\0')
            {
                return Err(invalid_path(path, "nul_link_target"));
            }
            if let Some(previous) = seen.insert(collision_key(path, os), path) {
                return Err(VibexError::validation(
                    "snapshot_path_case_collision",
                    "two workspace snapshot paths collide on the target filesystem",
                )
                .with_diagnostic("path", previous.to_string())
                .with_diagnostic("otherPath", path.to_string())
                .with_diagnostic("target_os", os.as_str()));
            }
        }
        for entry in &root.entries {
            let mut prefix = String::new();
            let segments: Vec<&str> = entry.rel_path.split('/').collect();
            for segment in &segments[..segments.len().saturating_sub(1)] {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(segment);
                if let Some(file) = seen.get(&collision_key(&prefix, os)) {
                    return Err(invalid_path(&entry.rel_path, "file_directory_conflict")
                        .with_diagnostic("otherPath", (*file).to_string()));
                }
            }
        }
        for deletion in &root.deletions {
            validate_relative_path(deletion)?;
            validate_representable(deletion, os)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::PathStyle;
    use vibex_core::workspace_snapshot::{
        SnapshotExclusionSummary, SnapshotFileEntry, SnapshotFileKind, SnapshotFileOrigin,
        SnapshotLimits, SnapshotRootFiles, SnapshotSource, WORKSPACE_SNAPSHOT_SCHEMA_V1,
    };

    fn manifest_with(paths: &[&str]) -> WorkspaceSnapshotManifest {
        WorkspaceSnapshotManifest {
            schema: WORKSPACE_SNAPSHOT_SCHEMA_V1.to_string(),
            snapshot_id: "id".to_string(),
            created_at_ms: 0,
            source: SnapshotSource {
                runtime_identity_key: None,
                project_id: None,
                path_style: PathStyle::Posix,
                roots: Vec::new(),
            },
            git: None,
            files: vec![SnapshotRootFiles {
                root_id: "primary".to_string(),
                entries: paths
                    .iter()
                    .map(|path| SnapshotFileEntry {
                        rel_path: (*path).to_string(),
                        kind: SnapshotFileKind::File,
                        size: 0,
                        sha256: String::new(),
                        origin: SnapshotFileOrigin::Untracked,
                        link_target: None,
                    })
                    .collect(),
                deletions: Vec::new(),
            }],
            parts: Vec::new(),
            exclusions: SnapshotExclusionSummary::default(),
            secret_findings: Vec::new(),
            limits: SnapshotLimits::port(),
        }
    }

    #[test]
    fn zip_slip_absolute_and_nul_paths_are_invalid() {
        for bad in [
            "",
            "/etc/passwd",
            "../escape",
            "a/../../escape",
            "a//b",
            "./a",
            "a/.",
            "C:/Windows/x",
            "c:x",
            "\\\\server\\share",
            "a\0b",
        ] {
            let error = validate_relative_path(bad).unwrap_err();
            assert_eq!(error.code, "snapshot_path_invalid", "{bad:?}");
        }
        for good in [
            "a",
            "src/lib.rs",
            ".env",
            "dir/.hidden/x",
            "..a/b..",
            "ü/é.txt",
        ] {
            assert!(validate_relative_path(good).is_ok(), "{good:?}");
        }
        // NFD input is rejected: manifests carry NFC.
        assert_eq!(
            validate_relative_path("e\u{301}.txt").unwrap_err().code,
            "snapshot_path_invalid"
        );
        assert_eq!(nfc_normalize("e\u{301}.txt"), "\u{e9}.txt");
    }

    #[test]
    fn git_directory_segments_and_their_filesystem_aliases_are_invalid() {
        for bad in [
            ".git",
            ".git/config",
            ".git/hooks/post-checkout",
            ".GIT/config",
            ".Git/HEAD",
            "sub/.git",
            "sub/.git/config",
            "a/b/.gIt/hooks/pre-commit",
            // NTFS drops trailing dots and spaces.
            ".git./config",
            ".git /config",
            ".git. ./config",
            // NTFS alternate data stream / attribute suffixes.
            ".git::$INDEX_ALLOCATION/config",
            ".git:stream",
            // NTFS 8.3 short names.
            "GIT~1/config",
            "git~1",
            "sub/Git~12/hooks",
            // HFS+ ignorable code points.
            ".g\u{200c}it/config",
            "\u{feff}.git/config",
            ".GI\u{200d}T",
        ] {
            let error = validate_relative_path(bad).unwrap_err();
            assert_eq!(error.code, "snapshot_path_invalid", "{bad:?}");
            assert!(
                error
                    .diagnostics
                    .iter()
                    .any(|diag| diag.key == "reason" && diag.value == "git_dir"),
                "{bad:?}"
            );
            assert!(is_git_path(bad), "{bad:?}");
        }
        for good in [
            ".gitignore",
            ".gitattributes",
            ".gitmodules",
            ".github/workflows/ci.yml",
            "git",
            "my.git",
            ".git-hooks/x",
            "git~",
            "git~a",
            "agit~1",
            "docs/.git-blame-ignore-revs",
        ] {
            assert!(validate_relative_path(good).is_ok(), "{good:?}");
            assert!(!is_git_path(good), "{good:?}");
        }
    }

    #[test]
    fn manifest_with_git_dir_entry_or_deletion_is_rejected_on_every_target() {
        for os in [TargetOs::Windows, TargetOs::MacOs, TargetOs::Linux] {
            let entry = manifest_with(&["ok.txt", ".GIT/config"]);
            assert_eq!(
                validate_manifest_paths(&entry, os).unwrap_err().code,
                "snapshot_path_invalid"
            );
            let mut deletion = manifest_with(&["ok.txt"]);
            deletion.files[0].deletions.push(".git".to_string());
            assert_eq!(
                validate_manifest_paths(&deletion, os).unwrap_err().code,
                "snapshot_path_invalid"
            );
        }
    }

    #[test]
    fn windows_invalid_names_are_unrepresentable_only_on_windows() {
        for bad in [
            "a:b.txt",
            "what?.md",
            "star*.rs",
            "pipe|x",
            "quote\".txt",
            "lt<gt>",
            "back\\slash",
            "dir/trailing.",
            "trailing /x",
            "CON",
            "con.txt",
            "dir/Nul.tar.gz",
            "COM1",
            "lpt9.log",
            "tab\there",
        ] {
            let error = validate_representable(bad, TargetOs::Windows).unwrap_err();
            assert_eq!(error.code, "snapshot_path_unrepresentable", "{bad:?}");
            assert!(
                error
                    .diagnostics
                    .iter()
                    .any(|diag| diag.key == "target_os" && diag.value == "windows")
            );
            assert!(validate_representable(bad, TargetOs::Linux).is_ok());
        }
        for good in [
            "CONSOLE.txt",
            "COM10",
            "auxiliary/x",
            "a.b.c",
            "nul_handler.rs",
        ] {
            assert!(
                validate_representable(good, TargetOs::Windows).is_ok(),
                "{good:?}"
            );
        }
    }

    #[test]
    fn case_and_normalization_collisions_depend_on_target() {
        let manifest = manifest_with(&["README.md", "readme.md"]);
        assert_eq!(
            validate_manifest_paths(&manifest, TargetOs::Windows)
                .unwrap_err()
                .code,
            "snapshot_path_case_collision"
        );
        assert_eq!(
            validate_manifest_paths(&manifest, TargetOs::MacOs)
                .unwrap_err()
                .code,
            "snapshot_path_case_collision"
        );
        assert!(validate_manifest_paths(&manifest, TargetOs::Linux).is_ok());

        let conflict = manifest_with(&["a", "a/b"]);
        assert_eq!(
            validate_manifest_paths(&conflict, TargetOs::Linux)
                .unwrap_err()
                .code,
            "snapshot_path_invalid"
        );
        let mut traversal = manifest_with(&["ok"]);
        traversal.files[0].deletions.push("../../x".to_string());
        assert_eq!(
            validate_manifest_paths(&traversal, TargetOs::Linux)
                .unwrap_err()
                .code,
            "snapshot_path_invalid"
        );
    }
}
