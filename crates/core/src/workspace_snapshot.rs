//! Workspace Snapshot manifest contracts.
//!
//! A Workspace Snapshot describes one or more workspace roots of a project at
//! a point in time: a git section (bundle of refs, stashes and per-root index
//! trees), an overlay of working-tree files that differ from `HEAD`, and the
//! immutable parts (git bundle, blob packs) that carry the bytes. The packer
//! and unpacker live in `crates/workspace-snapshot`; these DTOs live here so
//! every runtime, client and worker shares one decoder.
//!
//! See `docs/specs/runtime/workspace-snapshot-compute-port.md` Scenario A.

use serde::{Deserialize, Serialize};

use crate::error::{VibexError, VibexResult};
use crate::path_rewrite::PathStyle;

/// Schema identifier written into every v1 manifest.
pub const WORKSPACE_SNAPSHOT_SCHEMA_V1: &str = "vibex-workspace-snapshot.v1";
const WORKSPACE_SNAPSHOT_SCHEMA_PREFIX: &str = "vibex-workspace-snapshot.v";
/// Supported schema major version.
pub const WORKSPACE_SNAPSHOT_SCHEMA_MAJOR: u32 = 1;

/// Raw bytes per transfer chunk (JSON transport).
pub const WORKSPACE_SNAPSHOT_CHUNK_BYTES: u64 = 512 * 1024;
/// Upper bound of one blob pack part.
pub const WORKSPACE_SNAPSHOT_BLOB_PACK_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Files above this size are excluded with reason `too_large`.
pub const WORKSPACE_SNAPSHOT_MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Overlay byte budget for a project port.
pub const WORKSPACE_SNAPSHOT_MAX_TOTAL_BYTES_PORT: u64 = 2 * 1024 * 1024 * 1024;
/// Overlay byte budget for a compute worker job.
pub const WORKSPACE_SNAPSHOT_MAX_TOTAL_BYTES_WORKER: u64 = 1024 * 1024 * 1024;
/// Upper bound of the git bundle part.
pub const WORKSPACE_SNAPSHOT_MAX_BUNDLE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Maximum number of overlay entries across all roots.
pub const WORKSPACE_SNAPSHOT_MAX_FILE_COUNT: u64 = 200_000;
/// Maximum serialized manifest size.
pub const WORKSPACE_SNAPSHOT_MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// Most alternative spellings recorded for one root (see
/// [`SnapshotRoot::aliases`]).
pub const WORKSPACE_SNAPSHOT_MAX_ROOT_ALIASES: usize = 8;
/// Longest alias accepted, in bytes.
pub const WORKSPACE_SNAPSHOT_MAX_ROOT_ALIAS_BYTES: usize = 4096;
/// Untracked/ignored files at or below this size have their content scanned
/// for secrets.
pub const WORKSPACE_SNAPSHOT_SECRET_SCAN_MAX_BYTES: u64 = 1024 * 1024;

/// Namespace of the temporary refs written into the private staging
/// repository (never into the source repository).
pub const WORKSPACE_SNAPSHOT_REF_NAMESPACE: &str = "refs/vibex-port";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSnapshotManifest {
    pub schema: String,
    pub snapshot_id: String,
    pub created_at_ms: i64,
    pub source: SnapshotSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<SnapshotGit>,
    #[serde(default)]
    pub files: Vec<SnapshotRootFiles>,
    #[serde(default)]
    pub parts: Vec<SnapshotPartRef>,
    #[serde(default)]
    pub exclusions: SnapshotExclusionSummary,
    #[serde(default)]
    pub secret_findings: Vec<SecretFinding>,
    pub limits: SnapshotLimits,
}

impl WorkspaceSnapshotManifest {
    /// Rejects manifests whose schema major this build does not understand.
    pub fn validate_schema(&self) -> VibexResult<()> {
        let major = self
            .schema
            .strip_prefix(WORKSPACE_SNAPSHOT_SCHEMA_PREFIX)
            .and_then(|rest| rest.split('.').next())
            .and_then(|major| major.parse::<u32>().ok());
        if major != Some(WORKSPACE_SNAPSHOT_SCHEMA_MAJOR) {
            return Err(VibexError::validation(
                "snapshot_schema_unsupported",
                "workspace snapshot schema is not supported by this runtime",
            )
            .with_diagnostic("schema", self.schema.clone()));
        }
        Ok(())
    }

    pub fn root(&self, root_id: &str) -> Option<&SnapshotRoot> {
        self.source
            .roots
            .iter()
            .find(|root| root.root_id == root_id)
    }

    pub fn root_files(&self, root_id: &str) -> Option<&SnapshotRootFiles> {
        self.files.iter().find(|files| files.root_id == root_id)
    }

    pub fn part(&self, part_id: &str) -> Option<&SnapshotPartRef> {
        self.parts.iter().find(|part| part.part_id == part_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_identity_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Absolute-path convention of every `path` in this manifest, so a
    /// rewrite can convert drive-letter ↔ POSIX forms.
    pub path_style: PathStyle,
    pub roots: Vec<SnapshotRoot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotRootKind {
    Primary,
    ManagedWorktree,
    ExternalWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRoot {
    pub root_id: String,
    pub kind: SnapshotRootKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_worktree_name: Option<String>,
    /// Other absolute spellings of `path` on the source: the path the source
    /// runtime registered the workspace under when it differs from what git
    /// reports (a symlinked directory such as macOS `/var`, or a Windows 8.3
    /// short name). Sessions refer to the root by these, so the path rewrite
    /// maps them too. Never used for a filesystem operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotGitMode {
    /// No `.git`; the overlay carries every file (`tracked_clean` included).
    None,
    /// A bundle of `HEAD` only.
    Head,
    /// Every ref, stash and per-root index (project port default).
    #[default]
    All,
}

/// Object id format of the snapshotted repository.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotObjectFormat {
    #[default]
    Sha1,
    Sha256,
}

impl SnapshotObjectFormat {
    /// The value git expects for `--object-format`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
        }
    }

    /// Hex length of an object id in this format.
    pub const fn hex_len(self) -> usize {
        match self {
            Self::Sha1 => 40,
            Self::Sha256 => 64,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotGit {
    pub mode: SnapshotGitMode,
    /// Object format of every oid in this section (absent in older
    /// manifests, which were always SHA-1).
    #[serde(default)]
    pub object_format: SnapshotObjectFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_part: Option<String>,
    #[serde(default)]
    pub refs: Vec<SnapshotGitRef>,
    #[serde(default)]
    pub prerequisites: Vec<String>,
    /// Stashes, `stash@{0}` first. Messages live here because bundles keep
    /// no reflog.
    #[serde(default)]
    pub stashes: Vec<SnapshotStash>,
    #[serde(default)]
    pub index_trees: Vec<SnapshotIndexTree>,
    #[serde(default)]
    pub worktrees: Vec<SnapshotWorktree>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotGitRef {
    pub name: String,
    pub oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotStash {
    pub index: u32,
    pub oid: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotIndexTree {
    pub root_id: String,
    pub tree_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotWorktree {
    pub root_id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default)]
    pub detached: bool,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotRootFiles {
    pub root_id: String,
    #[serde(default)]
    pub entries: Vec<SnapshotFileEntry>,
    /// Tracked files present in `HEAD` but missing from the working tree.
    #[serde(default)]
    pub deletions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotFileKind {
    File,
    Exec,
    Symlink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotFileOrigin {
    TrackedClean,
    TrackedModified,
    Untracked,
    IgnoredSelected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotFileEntry {
    /// `/`-separated, NFC-normalised path relative to the root.
    pub rel_path: String,
    pub kind: SnapshotFileKind,
    /// Content size (for a symlink, the byte length of its target).
    pub size: u64,
    /// SHA-256 of the content (for a symlink, of its target string).
    pub sha256: String,
    pub origin: SnapshotFileOrigin,
    /// Link target, `/`-separated, for `kind: symlink`. Never dereferenced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotPartKind {
    GitBundle,
    BlobPack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotPartRef {
    pub part_id: String,
    pub kind: SnapshotPartKind,
    pub sha256: String,
    pub size: u64,
    pub chunk_bytes: u64,
    pub chunk_count: u64,
    /// Blob pack only: one zstd frame per blob.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blob_index: Vec<SnapshotBlobIndexEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotBlobIndexEntry {
    pub sha256: String,
    pub offset: u64,
    /// Compressed frame length.
    pub len: u64,
    /// Uncompressed blob size.
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotExclusionSummary {
    #[serde(default)]
    pub entries: Vec<SnapshotExclusion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotExclusionReason {
    TooLarge,
    ExcludeGlob,
    Submodule,
    NestedRepository,
    SpecialFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotExclusion {
    pub root_id: String,
    pub rel_path: String,
    pub reason: SnapshotExclusionReason,
}

/// A secret-scan hit. Carries the rule and location only, never the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretFinding {
    pub root_id: String,
    pub rel_path: String,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotLimits {
    pub chunk_bytes: u64,
    pub blob_pack_max_bytes: u64,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_file_count: u64,
    pub max_bundle_bytes: u64,
}

impl SnapshotLimits {
    /// Defaults for a project port.
    pub const fn port() -> Self {
        Self {
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
            blob_pack_max_bytes: WORKSPACE_SNAPSHOT_BLOB_PACK_MAX_BYTES,
            max_file_bytes: WORKSPACE_SNAPSHOT_MAX_FILE_BYTES,
            max_total_bytes: WORKSPACE_SNAPSHOT_MAX_TOTAL_BYTES_PORT,
            max_file_count: WORKSPACE_SNAPSHOT_MAX_FILE_COUNT,
            max_bundle_bytes: WORKSPACE_SNAPSHOT_MAX_BUNDLE_BYTES,
        }
    }

    /// Defaults for a compute worker job.
    pub const fn worker() -> Self {
        Self {
            max_total_bytes: WORKSPACE_SNAPSHOT_MAX_TOTAL_BYTES_WORKER,
            ..Self::port()
        }
    }

    /// These limits with every cap lowered to the hard ceilings of
    /// [`SnapshotLimits::port`]. A manifest is untrusted input, so restore
    /// enforces the capped form of the limits it declares.
    pub fn capped(self) -> Self {
        let ceiling = Self::port();
        Self {
            chunk_bytes: self.chunk_bytes,
            blob_pack_max_bytes: self.blob_pack_max_bytes.min(ceiling.blob_pack_max_bytes),
            max_file_bytes: self.max_file_bytes.min(ceiling.max_file_bytes),
            max_total_bytes: self.max_total_bytes.min(ceiling.max_total_bytes),
            max_file_count: self.max_file_count.min(ceiling.max_file_count),
            max_bundle_bytes: self.max_bundle_bytes.min(ceiling.max_bundle_bytes),
        }
    }
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self::port()
    }
}

/// What the packer includes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSelection {
    #[serde(default = "default_true")]
    pub include_untracked: bool,
    /// Git pathspec globs (relative to each root) selecting ignored files.
    #[serde(default)]
    pub ignored_globs: Vec<String>,
    /// Globs (relative to each root) excluded from the overlay.
    #[serde(default)]
    pub exclude_globs: Vec<String>,
    #[serde(default)]
    pub git_mode: SnapshotGitMode,
    /// Root ids or absolute root paths to include; empty means every root.
    #[serde(default)]
    pub include_roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_total_bytes: Option<u64>,
}

const fn default_true() -> bool {
    true
}

impl Default for SnapshotSelection {
    fn default() -> Self {
        Self {
            include_untracked: true,
            ignored_globs: Vec::new(),
            exclude_globs: Vec::new(),
            git_mode: SnapshotGitMode::All,
            include_roots: Vec::new(),
            max_file_bytes: None,
            max_total_bytes: None,
        }
    }
}

/// How restore treats symlinks the target cannot create.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotSymlinkPolicy {
    /// Fail with `snapshot_symlink_unsupported` listing the links.
    #[default]
    Create,
    /// Skip links that cannot be created and list them in the report. Links
    /// are never downgraded to copies.
    Skip,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(schema: &str) -> WorkspaceSnapshotManifest {
        WorkspaceSnapshotManifest {
            schema: schema.to_string(),
            snapshot_id: "00000000-0000-4000-8000-000000000000".to_string(),
            created_at_ms: 1,
            source: SnapshotSource {
                runtime_identity_key: None,
                project_id: None,
                path_style: PathStyle::Posix,
                roots: vec![SnapshotRoot {
                    root_id: "primary".to_string(),
                    kind: SnapshotRootKind::Primary,
                    path: "/src/app".to_string(),
                    branch: Some("main".to_string()),
                    head: None,
                    managed_worktree_name: None,
                    aliases: Vec::new(),
                }],
            },
            git: None,
            files: Vec::new(),
            parts: Vec::new(),
            exclusions: SnapshotExclusionSummary::default(),
            secret_findings: Vec::new(),
            limits: SnapshotLimits::port(),
        }
    }

    #[test]
    fn schema_major_gate_accepts_v1_minors_and_rejects_others() {
        assert!(
            manifest(WORKSPACE_SNAPSHOT_SCHEMA_V1)
                .validate_schema()
                .is_ok()
        );
        assert!(
            manifest("vibex-workspace-snapshot.v1.3")
                .validate_schema()
                .is_ok()
        );
        for bad in ["vibex-workspace-snapshot.v2", "other.v1", ""] {
            assert_eq!(
                manifest(bad).validate_schema().unwrap_err().code,
                "snapshot_schema_unsupported"
            );
        }
    }

    #[test]
    fn manifest_serde_is_camel_case_and_round_trips() {
        let value = manifest(WORKSPACE_SNAPSHOT_SCHEMA_V1);
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(json["snapshotId"], value.snapshot_id);
        assert_eq!(json["source"]["pathStyle"], "posix");
        assert_eq!(json["source"]["roots"][0]["kind"], "primary");
        assert_eq!(
            json["limits"]["maxFileBytes"],
            WORKSPACE_SNAPSHOT_MAX_FILE_BYTES
        );
        let decoded: WorkspaceSnapshotManifest = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, value);
        let selection: SnapshotSelection = serde_json::from_str("{}").unwrap();
        assert!(selection.include_untracked);
        assert_eq!(selection.git_mode, SnapshotGitMode::All);
    }

    #[test]
    fn git_object_format_defaults_to_sha1_for_older_manifests() {
        let git: SnapshotGit = serde_json::from_str(r#"{"mode":"all"}"#).unwrap();
        assert_eq!(git.object_format, SnapshotObjectFormat::Sha1);
        let json = serde_json::to_value(SnapshotGit {
            object_format: SnapshotObjectFormat::Sha256,
            ..git
        })
        .unwrap();
        assert_eq!(json["objectFormat"], "sha256");
        assert_eq!(SnapshotObjectFormat::Sha256.hex_len(), 64);
    }

    #[test]
    fn capped_limits_never_exceed_the_port_ceilings() {
        let huge = SnapshotLimits {
            chunk_bytes: 7,
            blob_pack_max_bytes: u64::MAX,
            max_file_bytes: u64::MAX,
            max_total_bytes: u64::MAX,
            max_file_count: u64::MAX,
            max_bundle_bytes: u64::MAX,
        }
        .capped();
        assert_eq!(
            huge,
            SnapshotLimits {
                chunk_bytes: 7,
                ..SnapshotLimits::port()
            }
        );
        assert_eq!(SnapshotLimits::worker().capped(), SnapshotLimits::worker());
    }

    #[test]
    fn secret_finding_never_has_a_value_field() {
        let finding = SecretFinding {
            root_id: "primary".to_string(),
            rel_path: ".env".to_string(),
            rule_id: "filename.dotenv".to_string(),
            line: Some(2),
        };
        let json = serde_json::to_value(&finding).unwrap();
        let mut keys: Vec<&String> = json.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["line", "relPath", "rootId", "ruleId"]);
    }
}
