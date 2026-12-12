//! Workspace Snapshot packer and unpacker.
//!
//! A snapshot captures one or more workspace roots of a git project (primary
//! checkout plus every worktree) at a point in time, so the project can be
//! restored elsewhere byte-for-byte:
//!
//! - a **git section** (`none` / `head` / `all`). In `all` mode every ref, each
//!   stash and every root's index tree travel in one bundle. The bundle is
//!   built from a private, alternates-backed staging repository
//!   (`vibex-snapshot-<snapshotId>.git`) that holds the extra
//!   `refs/vibex-port/<snapshotId>/…` refs, so the source repository's refs are
//!   never written;
//! - an **overlay** of working-tree files whose raw bytes differ from `HEAD`
//!   (tracked-modified, untracked, explicitly selected ignored files) plus
//!   deletions, stored as deduplicated zstd frames in blob packs, hashed with
//!   SHA-256, with exec bits and symlinks (never followed);
//! - a versioned **manifest** ([`vibex_core::workspace_snapshot`]).
//!
//! Restore validates every path for the target OS, verifies part hashes,
//! rebuilds the repository in a staging directory next to the target, renames
//! it into place, recreates worktrees, and post-verifies the overlay hashes.
//!
//! Phase 1 is local → local: a snapshot is a directory (`manifest.json` +
//! `parts/<partId>`). Chunked transfer between runtimes builds on the same
//! layout later. See `docs/specs/runtime/workspace-snapshot-compute-port.md`.

mod blob_pack;
mod fsutil;
mod git;
mod pack;
mod paths;
mod restore;
mod secrets;
mod staging;

pub use pack::{ManagedWorktreeHint, PackOptions, PackedSnapshot, pack_workspace_snapshot};
pub use paths::{
    TargetOs, nfc_normalize, validate_manifest_paths, validate_relative_path,
    validate_representable,
};
pub use restore::{
    RestoreOptions, RestoreReport, RestoredRoot, read_manifest, restore_workspace_snapshot,
};
pub use secrets::{filename_secret_rule, scan_content_for_secrets};
pub use staging::{STAGING_REPO_PREFIX, STAGING_REPO_SUFFIX, sweep_stale_staging_repos};

/// File name of the manifest inside a snapshot directory.
pub const MANIFEST_FILE_NAME: &str = "manifest.json";
/// Directory holding the immutable parts inside a snapshot directory.
pub const PARTS_DIR_NAME: &str = "parts";
/// Prefix of the restore staging directory created next to the target.
pub const RESTORE_STAGING_PREFIX: &str = ".vibex-port-";
