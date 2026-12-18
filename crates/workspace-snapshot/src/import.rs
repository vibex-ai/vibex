//! Receiver side of a chunked snapshot transfer (#46 Phase 2).
//!
//! An [`ImportStaging`] directory (`<staging root>/imports/<importId>/`)
//! holds the downloaded snapshot in the layout restore reads (`snapshot/`
//! with `manifest.json` and `parts/`). The manifest is untrusted input: it is
//! validated for the target OS and bounded by the capped limits before a
//! single part is requested ([`validate_incoming_manifest`]). Parts are
//! appended chunk by chunk to `parts/<id>.partial`; each chunk is checked
//! against its own hash and length before it is written, and a part becomes
//! `parts/<id>` only after its SHA-256 matches the manifest. Progress is the
//! partial file itself, so a download resumes after a restart from the last
//! whole chunk, and a part that fails its hash is discarded on its own.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use vibex_core::project_port::{
    PROJECT_PORT_MANIFEST_PART_ID, ProjectPortPartInfo, expected_chunk_len,
    validate_chunk_geometry, validate_transfer_id,
};
use vibex_core::workspace_snapshot::{
    SnapshotFileKind, SnapshotPartKind, SnapshotPartRef, SnapshotRootKind,
    WorkspaceSnapshotManifest,
};
use vibex_core::{VibexError, VibexResult};

use crate::blob_pack::{check_manifest_limits, hash_file};
use crate::export::{create_private_dir_all, write_file_atomic};
use crate::fsutil::{io_error, remove_tree, sha256_hex};
use crate::restore::validate_ids;
use crate::{MANIFEST_FILE_NAME, PARTS_DIR_NAME, TargetOs, read_manifest, validate_manifest_paths};

/// Directory under the staging root holding receiver-side transfers.
pub const IMPORTS_DIR_NAME: &str = "imports";
const SNAPSHOT_DIR_NAME: &str = "snapshot";
const PARTIAL_SUFFIX: &str = "partial";
/// Most roots a received snapshot may restore (each is a `git worktree add`).
pub const MAX_INCOMING_ROOTS: usize = 256;
/// Most stashes a received snapshot may restore (each is a `git stash store`).
pub const MAX_INCOMING_STASHES: usize = 1024;

fn manifest_invalid(message: &'static str, key: &'static str, value: &str) -> VibexError {
    VibexError::validation("snapshot_manifest_invalid", message)
        .with_diagnostic(key, value.to_string())
}

/// Everything a receiver checks on a manifest before it downloads a part:
/// schema, ids, exactly one primary root, every path for `os` (traversal,
/// `.git` segments, reserved names, case and NFC collisions, a file that
/// would also be a directory), the capped size limits (including deduplicated
/// write amplification), and transfer geometry. Parts are bounded so the
/// download itself stays proportional to what restore may write: every part
/// has a valid chunk geometry, the only bundle is the one the git section
/// names, and every blob in a pack is unique and used by a file entry.
pub fn validate_incoming_manifest(
    manifest: &WorkspaceSnapshotManifest,
    os: TargetOs,
) -> VibexResult<()> {
    manifest.validate_schema()?;
    validate_ids(manifest)?;
    if manifest.source.roots.len() > MAX_INCOMING_ROOTS {
        return Err(restore_limit("roots"));
    }
    let primaries = manifest
        .source
        .roots
        .iter()
        .filter(|root| root.kind == SnapshotRootKind::Primary)
        .count();
    if primaries != 1 {
        return Err(manifest_invalid(
            "workspace snapshot needs exactly one primary root",
            "snapshotId",
            &manifest.snapshot_id,
        ));
    }
    if manifest
        .git
        .as_ref()
        .is_some_and(|git| git.stashes.len() > MAX_INCOMING_STASHES)
    {
        return Err(restore_limit("stashes"));
    }
    validate_manifest_paths(manifest, os)?;
    check_manifest_limits(manifest)?;

    let referenced: HashSet<&str> = manifest
        .files
        .iter()
        .flat_map(|root| &root.entries)
        .filter(|entry| entry.kind != SnapshotFileKind::Symlink)
        .map(|entry| entry.sha256.as_str())
        .collect();
    let bundle_part = manifest
        .git
        .as_ref()
        .and_then(|git| git.bundle_part.as_deref());
    let mut blobs = HashSet::new();
    for part in &manifest.parts {
        if part.part_id == PROJECT_PORT_MANIFEST_PART_ID {
            return Err(manifest_invalid(
                "workspace snapshot part id is reserved",
                "partId",
                &part.part_id,
            ));
        }
        validate_chunk_geometry(&part.part_id, part.size, part.chunk_bytes, part.chunk_count)?;
        match part.kind {
            SnapshotPartKind::GitBundle => {
                if bundle_part != Some(part.part_id.as_str()) {
                    return Err(manifest_invalid(
                        "workspace snapshot carries a git bundle its git section does not name",
                        "partId",
                        &part.part_id,
                    ));
                }
            }
            SnapshotPartKind::BlobPack => {
                let mut frames = 0u64;
                for entry in &part.blob_index {
                    if !blobs.insert(entry.sha256.as_str())
                        || !referenced.contains(entry.sha256.as_str())
                    {
                        return Err(manifest_invalid(
                            "workspace snapshot blob is duplicated or unused",
                            "sha256",
                            &entry.sha256,
                        ));
                    }
                    frames = frames.saturating_add(entry.len);
                }
                if part.blob_index.is_empty() || part.size > frames {
                    return Err(manifest_invalid(
                        "workspace snapshot blob pack carries bytes no blob uses",
                        "partId",
                        &part.part_id,
                    ));
                }
            }
        }
    }
    if let Some(bundle) = bundle_part
        && !manifest
            .parts
            .iter()
            .any(|part| part.part_id == bundle && part.kind == SnapshotPartKind::GitBundle)
    {
        return Err(manifest_invalid(
            "workspace snapshot git bundle part is missing",
            "partId",
            bundle,
        ));
    }
    Ok(())
}

fn restore_limit(limit: &'static str) -> VibexError {
    VibexError::validation(
        "snapshot_limit_exceeded",
        "workspace snapshot exceeds a restore limit",
    )
    .with_diagnostic("limit", limit)
}

fn chunk_corrupt(part_id: &str, reason: &'static str) -> VibexError {
    VibexError::validation(
        "snapshot_chunk_corrupt",
        "a downloaded chunk does not match its hash or length",
    )
    .with_diagnostic("partId", part_id.to_string())
    .with_diagnostic("reason", reason)
}

/// How much of one part is on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartProgress {
    /// The part is complete and matched its manifest hash.
    pub complete: bool,
    /// The next chunk to download (`chunk_count` when complete).
    pub next_chunk: u64,
    /// Bytes of this part already on disk.
    pub bytes_done: u64,
}

/// One receiver-side transfer.
#[derive(Debug, Clone)]
pub struct ImportStaging {
    dir: PathBuf,
}

impl ImportStaging {
    /// Opens (creating if needed) `<staging_root>/imports/<import_id>/`.
    pub fn open(staging_root: &Path, import_id: &str) -> VibexResult<Self> {
        validate_transfer_id(import_id)?;
        let dir = staging_root.join(IMPORTS_DIR_NAME).join(import_id);
        create_private_dir_all(&dir)?;
        let parts = dir.join(SNAPSHOT_DIR_NAME).join(PARTS_DIR_NAME);
        fs::create_dir_all(&parts)
            .map_err(|error| io_error("snapshot_staging_failed", &parts, &error))?;
        Ok(Self { dir })
    }

    /// The transfer's own directory, where callers keep their journal.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The snapshot directory restore reads.
    pub fn snapshot_dir(&self) -> PathBuf {
        self.dir.join(SNAPSHOT_DIR_NAME)
    }

    fn parts_dir(&self) -> PathBuf {
        self.snapshot_dir().join(PARTS_DIR_NAME)
    }

    fn part_path(&self, part_id: &str) -> PathBuf {
        self.parts_dir().join(part_id)
    }

    fn partial_path(&self, part_id: &str) -> PathBuf {
        self.parts_dir().join(format!("{part_id}.{PARTIAL_SUFFIX}"))
    }

    /// The manifest accepted earlier, validated again for `os`.
    pub fn stored_manifest(&self, os: TargetOs) -> VibexResult<Option<WorkspaceSnapshotManifest>> {
        if !self.snapshot_dir().join(MANIFEST_FILE_NAME).is_file() {
            return Ok(None);
        }
        let manifest = read_manifest(&self.snapshot_dir())?;
        validate_incoming_manifest(&manifest, os)?;
        Ok(Some(manifest))
    }

    /// Verifies the downloaded manifest bytes against `info`, validates the
    /// manifest for `os` and stores it. Parts kept from an earlier manifest
    /// survive only when the new manifest lists them with the same hash and
    /// size; everything else on disk is discarded.
    pub fn accept_manifest(
        &self,
        bytes: &[u8],
        info: &ProjectPortPartInfo,
        os: TargetOs,
    ) -> VibexResult<WorkspaceSnapshotManifest> {
        info.validate_manifest_part()?;
        if bytes.len() as u64 != info.size || sha256_hex(bytes) != info.sha256 {
            return Err(VibexError::validation(
                "snapshot_part_corrupt",
                "the downloaded manifest does not match its hash",
            )
            .with_diagnostic("partId", PROJECT_PORT_MANIFEST_PART_ID));
        }
        let manifest: WorkspaceSnapshotManifest =
            serde_json::from_slice(bytes).map_err(|error| {
                VibexError::validation(
                    "snapshot_schema_unsupported",
                    "workspace snapshot manifest could not be decoded",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        validate_incoming_manifest(&manifest, os)?;
        let previous = read_manifest(&self.snapshot_dir()).ok();
        self.retain_parts(&manifest, previous.as_ref())?;
        write_file_atomic(&self.snapshot_dir().join(MANIFEST_FILE_NAME), bytes)?;
        Ok(manifest)
    }

    fn retain_parts(
        &self,
        manifest: &WorkspaceSnapshotManifest,
        previous: Option<&WorkspaceSnapshotManifest>,
    ) -> VibexResult<()> {
        let read_dir = fs::read_dir(self.parts_dir())
            .map_err(|error| io_error("snapshot_staging_failed", &self.parts_dir(), &error))?;
        for item in read_dir.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let part_id = name
                .strip_suffix(&format!(".{PARTIAL_SUFFIX}"))
                .unwrap_or(&name);
            // A complete or partial part carries the bytes of the part the
            // previous manifest named; it stays only if the new manifest
            // names identical bytes in an identical geometry.
            let keep = match (
                manifest.part(part_id),
                previous.and_then(|old| old.part(part_id)),
            ) {
                (Some(new), Some(old)) => {
                    new.sha256 == old.sha256
                        && new.size == old.size
                        && new.chunk_bytes == old.chunk_bytes
                }
                _ => false,
            };
            if !keep {
                remove_tree(&item.path())
                    .map_err(|error| io_error("snapshot_staging_failed", &item.path(), &error))?;
            }
        }
        Ok(())
    }

    /// What of `part` is on disk. A partial file is trimmed to whole
    /// chunks; a complete part of the wrong size is discarded.
    pub fn part_progress(&self, part: &SnapshotPartRef) -> VibexResult<PartProgress> {
        let done = self.part_path(&part.part_id);
        match fs::symlink_metadata(&done) {
            Ok(metadata) if metadata.is_file() && metadata.len() == part.size => {
                return Ok(PartProgress {
                    complete: true,
                    next_chunk: part.chunk_count,
                    bytes_done: part.size,
                });
            }
            Ok(_) => {
                remove_tree(&done)
                    .map_err(|error| io_error("snapshot_staging_failed", &done, &error))?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error("snapshot_staging_failed", &done, &error)),
        }
        let partial = self.partial_path(&part.part_id);
        let len = match fs::symlink_metadata(&partial) {
            Ok(metadata) if metadata.is_file() => metadata.len(),
            Ok(_) => {
                remove_tree(&partial)
                    .map_err(|error| io_error("snapshot_staging_failed", &partial, &error))?;
                0
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(io_error("snapshot_staging_failed", &partial, &error)),
        };
        let chunk_bytes = part.chunk_bytes.max(1);
        let (next_chunk, bytes_done) = if len == part.size {
            // Every chunk is on disk; the last one may be short.
            (part.chunk_count, len)
        } else if len > part.size {
            (0, 0)
        } else {
            let whole = (len / chunk_bytes).min(part.chunk_count);
            (whole, whole * chunk_bytes)
        };
        if bytes_done != len {
            let file = OpenOptions::new()
                .write(true)
                .open(&partial)
                .map_err(|error| io_error("snapshot_staging_failed", &partial, &error))?;
            file.set_len(bytes_done)
                .map_err(|error| io_error("snapshot_staging_failed", &partial, &error))?;
        }
        Ok(PartProgress {
            complete: false,
            next_chunk,
            bytes_done,
        })
    }

    /// Appends chunk `chunk_index` of `part` after checking its position,
    /// length and hash. Nothing is written when any check fails.
    pub fn write_chunk(
        &self,
        part: &SnapshotPartRef,
        chunk_index: u64,
        data: &[u8],
        sha256: &str,
    ) -> VibexResult<()> {
        let progress = self.part_progress(part)?;
        if progress.complete || chunk_index != progress.next_chunk {
            return Err(VibexError::validation(
                "snapshot_chunk_out_of_order",
                "a chunk arrived out of order",
            )
            .with_diagnostic("partId", part.part_id.clone()));
        }
        if chunk_index >= part.chunk_count
            || data.len() as u64 != expected_chunk_len(part.size, part.chunk_bytes, chunk_index)
        {
            return Err(chunk_corrupt(&part.part_id, "length"));
        }
        if sha256_hex(data) != sha256 {
            return Err(chunk_corrupt(&part.part_id, "sha256"));
        }
        let path = self.partial_path(&part.part_id);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| io_error("snapshot_write_failed", &path, &error))?;
        file.write_all(data)
            .map_err(|error| io_error("snapshot_write_failed", &path, &error))
    }

    /// Promotes a fully downloaded part after checking its manifest hash. A
    /// part that does not match is discarded, so only it is fetched again.
    pub fn finish_part(&self, part: &SnapshotPartRef) -> VibexResult<()> {
        let partial = self.partial_path(&part.part_id);
        if !partial.is_file() && part.size == 0 {
            fs::write(&partial, [])
                .map_err(|error| io_error("snapshot_write_failed", &partial, &error))?;
        }
        let (sha256, size) = hash_file(&partial)?;
        if sha256 != part.sha256 || size != part.size {
            let _ = remove_tree(&partial);
            return Err(VibexError::validation(
                "snapshot_part_corrupt",
                "a downloaded part does not match its manifest hash",
            )
            .with_diagnostic("partId", part.part_id.clone()));
        }
        let done = self.part_path(&part.part_id);
        fs::rename(&partial, &done)
            .map_err(|error| io_error("snapshot_write_failed", &done, &error))
    }

    /// Every part of `manifest` that is not complete yet.
    pub fn missing_parts<'a>(
        &self,
        manifest: &'a WorkspaceSnapshotManifest,
    ) -> VibexResult<Vec<&'a SnapshotPartRef>> {
        let mut missing = Vec::new();
        for part in &manifest.parts {
            if !self.part_progress(part)?.complete {
                missing.push(part);
            }
        }
        Ok(missing)
    }

    /// Deletes the whole transfer directory.
    pub fn remove(&self) -> VibexResult<()> {
        remove_tree(&self.dir)
            .map_err(|error| io_error("snapshot_staging_failed", &self.dir, &error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::PathStyle;
    use vibex_core::workspace_snapshot::{
        SnapshotBlobIndexEntry, SnapshotExclusionSummary, SnapshotFileEntry, SnapshotFileOrigin,
        SnapshotGit, SnapshotGitMode, SnapshotLimits, SnapshotObjectFormat, SnapshotRoot,
        SnapshotRootFiles, SnapshotSource, WORKSPACE_SNAPSHOT_CHUNK_BYTES,
        WORKSPACE_SNAPSHOT_SCHEMA_V1,
    };

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn root(root_id: &str, kind: SnapshotRootKind) -> SnapshotRoot {
        SnapshotRoot {
            root_id: root_id.to_string(),
            kind,
            path: format!("/src/{root_id}"),
            branch: None,
            head: None,
            managed_worktree_name: None,
            aliases: Vec::new(),
        }
    }

    fn file(rel_path: &str, sha256: &str, size: u64) -> SnapshotFileEntry {
        SnapshotFileEntry {
            rel_path: rel_path.to_string(),
            kind: SnapshotFileKind::File,
            size,
            sha256: sha256.to_string(),
            origin: SnapshotFileOrigin::Untracked,
            link_target: None,
        }
    }

    fn pack(part_id: &str, blobs: &[(&str, u64)]) -> SnapshotPartRef {
        let mut offset = 0;
        let blob_index = blobs
            .iter()
            .map(|(sha256, size)| {
                let entry = SnapshotBlobIndexEntry {
                    sha256: (*sha256).to_string(),
                    offset,
                    len: 16,
                    size: *size,
                };
                offset += 16;
                entry
            })
            .collect();
        SnapshotPartRef {
            part_id: part_id.to_string(),
            kind: SnapshotPartKind::BlobPack,
            sha256: SHA_A.to_string(),
            size: offset,
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
            chunk_count: 1,
            blob_index,
        }
    }

    /// A well-formed manifest: one primary root, one file, one blob pack.
    fn manifest() -> WorkspaceSnapshotManifest {
        WorkspaceSnapshotManifest {
            schema: WORKSPACE_SNAPSHOT_SCHEMA_V1.to_string(),
            snapshot_id: "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string(),
            created_at_ms: 1,
            source: SnapshotSource {
                runtime_identity_key: None,
                project_id: None,
                path_style: PathStyle::Posix,
                roots: vec![root("primary", SnapshotRootKind::Primary)],
            },
            git: None,
            files: vec![SnapshotRootFiles {
                root_id: "primary".to_string(),
                entries: vec![file("src/a.rs", SHA_A, 10)],
                deletions: Vec::new(),
            }],
            parts: vec![pack("blob-pack-0001", &[(SHA_A, 10)])],
            exclusions: SnapshotExclusionSummary::default(),
            secret_findings: Vec::new(),
            limits: SnapshotLimits::port(),
        }
    }

    fn code(manifest: &WorkspaceSnapshotManifest, os: TargetOs) -> String {
        validate_incoming_manifest(manifest, os)
            .err()
            .map(|error| error.code)
            .unwrap_or_default()
    }

    #[test]
    fn a_well_formed_manifest_is_accepted() {
        for os in [TargetOs::Linux, TargetOs::MacOs, TargetOs::Windows] {
            validate_incoming_manifest(&manifest(), os).unwrap();
        }
    }

    #[test]
    fn traversal_git_dirs_and_symlink_ancestors_are_refused() {
        for bad in [
            "../escape",
            "a/../../escape",
            "/etc/passwd",
            "C:/x",
            ".git/config",
        ] {
            let mut hostile = manifest();
            hostile.files[0].entries[0].rel_path = bad.to_string();
            assert_eq!(
                code(&hostile, TargetOs::Linux),
                "snapshot_path_invalid",
                "{bad}"
            );
        }
        for git_alias in [".GIT/hooks/pre-commit", "sub/.git/config", ".git./config"] {
            let mut hostile = manifest();
            hostile.files[0].entries[0].rel_path = git_alias.to_string();
            assert_eq!(
                code(&hostile, TargetOs::Windows),
                "snapshot_path_invalid",
                "{git_alias}"
            );
        }
        let mut deletion = manifest();
        deletion.files[0].deletions = vec![".git/HEAD".to_string()];
        assert_eq!(code(&deletion, TargetOs::Linux), "snapshot_path_invalid");

        // A symlink to anywhere, then a file written through it.
        let mut through_link = manifest();
        through_link.files[0].entries.insert(
            0,
            SnapshotFileEntry {
                rel_path: "src".to_string(),
                kind: SnapshotFileKind::Symlink,
                size: 4,
                sha256: SHA_B.to_string(),
                origin: SnapshotFileOrigin::Untracked,
                link_target: Some("/etc".to_string()),
            },
        );
        assert_eq!(
            code(&through_link, TargetOs::Linux),
            "snapshot_path_invalid"
        );
    }

    #[test]
    fn case_collisions_are_refused_on_case_insensitive_targets_only() {
        let mut colliding = manifest();
        colliding.files[0].entries.push(file("SRC/A.rs", SHA_A, 10));
        assert_eq!(
            code(&colliding, TargetOs::Windows),
            "snapshot_path_case_collision"
        );
        assert_eq!(
            code(&colliding, TargetOs::MacOs),
            "snapshot_path_case_collision"
        );
        validate_incoming_manifest(&colliding, TargetOs::Linux).unwrap();
    }

    #[test]
    fn declared_sizes_and_counts_are_capped_whatever_the_manifest_claims() {
        let mut huge_count = manifest();
        huge_count.limits = SnapshotLimits {
            max_file_count: u64::MAX,
            ..SnapshotLimits::port()
        };
        huge_count.files[0].entries = (0..=SnapshotLimits::port().max_file_count)
            .map(|index| file(&format!("f{index}"), SHA_A, 10))
            .collect();
        assert_eq!(
            code(&huge_count, TargetOs::Linux),
            "snapshot_limit_exceeded"
        );

        let mut huge_blob = manifest();
        huge_blob.limits.max_file_bytes = u64::MAX;
        huge_blob.parts[0].blob_index[0].size = u64::MAX / 2;
        assert_eq!(code(&huge_blob, TargetOs::Linux), "snapshot_limit_exceeded");

        // One tiny blob written 1,000 times over the declared total.
        let mut amplified = manifest();
        amplified.limits.max_total_bytes = u64::MAX;
        amplified.parts[0].blob_index[0].size = 256 * 1024 * 1024;
        amplified.parts[0].blob_index[0].len = 8;
        amplified.parts[0].size = 8;
        amplified.files[0].entries = (0..1000)
            .map(|index| file(&format!("copy-{index}"), SHA_A, 256 * 1024 * 1024))
            .collect();
        assert_eq!(code(&amplified, TargetOs::Linux), "snapshot_limit_exceeded");

        let mut many_roots = manifest();
        many_roots.source.roots.extend(
            (0..MAX_INCOMING_ROOTS)
                .map(|index| root(&format!("wt{index}"), SnapshotRootKind::ExternalWorktree)),
        );
        assert_eq!(
            code(&many_roots, TargetOs::Linux),
            "snapshot_limit_exceeded"
        );
    }

    #[test]
    fn download_geometry_cannot_carry_unbounded_or_unused_bytes() {
        let mut big_chunks = manifest();
        big_chunks.parts[0].chunk_bytes = 4 * WORKSPACE_SNAPSHOT_CHUNK_BYTES;
        assert_eq!(
            code(&big_chunks, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut lying_count = manifest();
        lying_count.parts[0].chunk_count = 1_000_000;
        assert_eq!(
            code(&lying_count, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut padded = manifest();
        padded.parts[0].size += 1024 * 1024;
        padded.parts[0].chunk_count = 3;
        assert_eq!(code(&padded, TargetOs::Linux), "snapshot_manifest_invalid");

        let mut unused = manifest();
        unused.parts.push(pack("blob-pack-0002", &[(SHA_B, 10)]));
        assert_eq!(code(&unused, TargetOs::Linux), "snapshot_manifest_invalid");

        let mut duplicated = manifest();
        duplicated
            .parts
            .push(pack("blob-pack-0002", &[(SHA_A, 10)]));
        assert_eq!(
            code(&duplicated, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut reserved = manifest();
        reserved.parts[0].part_id = PROJECT_PORT_MANIFEST_PART_ID.to_string();
        assert_eq!(
            code(&reserved, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut stray_bundle = manifest();
        stray_bundle.parts.push(SnapshotPartRef {
            part_id: "git-bundle".to_string(),
            kind: SnapshotPartKind::GitBundle,
            sha256: SHA_B.to_string(),
            size: 1,
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
            chunk_count: 1,
            blob_index: Vec::new(),
        });
        assert_eq!(
            code(&stray_bundle, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut missing_bundle = manifest();
        missing_bundle.git = Some(SnapshotGit {
            mode: SnapshotGitMode::All,
            object_format: SnapshotObjectFormat::Sha1,
            bundle_part: Some("git-bundle".to_string()),
            refs: Vec::new(),
            prerequisites: Vec::new(),
            stashes: Vec::new(),
            index_trees: Vec::new(),
            worktrees: Vec::new(),
        });
        assert_eq!(
            code(&missing_bundle, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );
    }

    #[test]
    fn root_shape_and_schema_are_checked() {
        let mut no_primary = manifest();
        no_primary.source.roots[0].kind = SnapshotRootKind::ExternalWorktree;
        assert_eq!(
            code(&no_primary, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut two_primaries = manifest();
        two_primaries
            .source
            .roots
            .push(root("other", SnapshotRootKind::Primary));
        assert_eq!(
            code(&two_primaries, TargetOs::Linux),
            "snapshot_manifest_invalid"
        );

        let mut future = manifest();
        future.schema = "vibex-workspace-snapshot.v2".to_string();
        assert_eq!(
            code(&future, TargetOs::Linux),
            "snapshot_schema_unsupported"
        );

        let mut bad_id = manifest();
        bad_id.snapshot_id = "../../etc".to_string();
        assert_eq!(code(&bad_id, TargetOs::Linux), "snapshot_manifest_invalid");

        // Aliases only feed the path rewrite, yet they are bounded and must
        // be absolute paths of the source's style.
        let mut aliased = manifest();
        aliased.source.roots[0].aliases = vec!["/var/src/primary".to_string()];
        validate_incoming_manifest(&aliased, TargetOs::Linux).unwrap();
        for bad in ["relative/app", "/src/app\nrm -rf /", "C:\\src\\app"] {
            let mut hostile = manifest();
            hostile.source.roots[0].aliases = vec![bad.to_string()];
            assert_eq!(
                code(&hostile, TargetOs::Linux),
                "snapshot_manifest_invalid",
                "{bad:?}"
            );
        }
        let mut windows = manifest();
        windows.source.path_style = PathStyle::Windows;
        windows.source.roots[0].aliases = vec![
            "C:\\Users\\RUNNER~1\\app".to_string(),
            "\\\\server\\share\\app".to_string(),
        ];
        validate_incoming_manifest(&windows, TargetOs::Linux).unwrap();
        let mut many = manifest();
        many.source.roots[0].aliases = (0
            ..=vibex_core::workspace_snapshot::WORKSPACE_SNAPSHOT_MAX_ROOT_ALIASES)
            .map(|index| format!("/alias/{index}"))
            .collect();
        assert_eq!(code(&many, TargetOs::Linux), "snapshot_manifest_invalid");
    }

    fn sample_part(content: &[u8], chunk_bytes: u64) -> SnapshotPartRef {
        SnapshotPartRef {
            part_id: "git-bundle".to_string(),
            kind: SnapshotPartKind::GitBundle,
            sha256: sha256_hex(content),
            size: content.len() as u64,
            chunk_bytes,
            chunk_count: (content.len() as u64).div_ceil(chunk_bytes).max(1),
            blob_index: Vec::new(),
        }
    }

    fn chunk(content: &[u8], chunk_bytes: u64, index: u64) -> &[u8] {
        let start = (index * chunk_bytes) as usize;
        let end = (start + chunk_bytes as usize).min(content.len());
        &content[start..end]
    }

    #[test]
    fn chunks_resume_after_a_restart_and_a_torn_write() {
        let temp = tempfile::tempdir().unwrap();
        let import_id = "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21";
        let content: Vec<u8> = (0..10_000u32).map(|n| (n % 251) as u8).collect();
        let part = sample_part(&content, 1024);
        let staging = ImportStaging::open(temp.path(), import_id).unwrap();
        for index in 0..3 {
            let data = chunk(&content, 1024, index);
            staging
                .write_chunk(&part, index, data, &sha256_hex(data))
                .unwrap();
        }
        // A replayed chunk is refused instead of written twice.
        let replay = chunk(&content, 1024, 1);
        assert_eq!(
            staging
                .write_chunk(&part, 1, replay, &sha256_hex(replay))
                .unwrap_err()
                .code,
            "snapshot_chunk_out_of_order"
        );

        // "Restart" mid-write: half a chunk landed on disk.
        let partial = staging.partial_path(&part.part_id);
        let mut file = OpenOptions::new().append(true).open(&partial).unwrap();
        file.write_all(&content[3072..3500]).unwrap();
        drop(file);
        let reopened = ImportStaging::open(temp.path(), import_id).unwrap();
        let progress = reopened.part_progress(&part).unwrap();
        assert_eq!(progress.next_chunk, 3);
        assert_eq!(progress.bytes_done, 3072);
        assert_eq!(fs::metadata(&partial).unwrap().len(), 3072);

        for index in 3..part.chunk_count {
            let data = chunk(&content, 1024, index);
            reopened
                .write_chunk(&part, index, data, &sha256_hex(data))
                .unwrap();
        }
        // The last chunk is short; reading progress must not trim it.
        let progress = reopened.part_progress(&part).unwrap();
        assert_eq!(progress.next_chunk, part.chunk_count);
        assert_eq!(progress.bytes_done, part.size);
        reopened.finish_part(&part).unwrap();
        assert!(reopened.part_progress(&part).unwrap().complete);
        assert_eq!(
            fs::read(reopened.part_path(&part.part_id)).unwrap(),
            content
        );
    }

    #[test]
    fn corrupt_chunks_and_parts_are_rejected_and_only_that_part_is_dropped() {
        let temp = tempfile::tempdir().unwrap();
        let staging =
            ImportStaging::open(temp.path(), "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21").unwrap();
        let content = vec![7u8; 3000];
        let part = sample_part(&content, 1024);
        let data = chunk(&content, 1024, 0);
        let mut flipped = data.to_vec();
        flipped[0] ^= 1;
        assert_eq!(
            staging
                .write_chunk(&part, 0, &flipped, &sha256_hex(data))
                .unwrap_err()
                .code,
            "snapshot_chunk_corrupt"
        );
        assert_eq!(
            staging
                .write_chunk(&part, 0, &data[..100], &sha256_hex(&data[..100]))
                .unwrap_err()
                .code,
            "snapshot_chunk_corrupt"
        );
        assert_eq!(staging.part_progress(&part).unwrap().next_chunk, 0);

        // Every chunk matches its own hash, but the source lied about the
        // part: the assembled part fails the manifest hash and is dropped.
        let lying = SnapshotPartRef {
            sha256: SHA_A.to_string(),
            ..part.clone()
        };
        for index in 0..lying.chunk_count {
            let data = chunk(&content, 1024, index);
            staging
                .write_chunk(&lying, index, data, &sha256_hex(data))
                .unwrap();
        }
        assert_eq!(
            staging.finish_part(&lying).unwrap_err().code,
            "snapshot_part_corrupt"
        );
        let progress = staging.part_progress(&lying).unwrap();
        assert!(!progress.complete);
        assert_eq!(progress.next_chunk, 0);
    }

    #[test]
    fn a_new_manifest_keeps_only_identical_parts() {
        let temp = tempfile::tempdir().unwrap();
        let staging =
            ImportStaging::open(temp.path(), "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21").unwrap();
        let info = |bytes: &[u8]| ProjectPortPartInfo {
            part_id: PROJECT_PORT_MANIFEST_PART_ID.to_string(),
            sha256: sha256_hex(bytes),
            size: bytes.len() as u64,
            chunk_bytes: WORKSPACE_SNAPSHOT_CHUNK_BYTES,
            chunk_count: 1,
        };
        let first = manifest();
        let bytes = serde_json::to_vec(&first).unwrap();
        staging
            .accept_manifest(&bytes, &info(&bytes), TargetOs::Linux)
            .unwrap();
        let tampered = [&bytes[..], b" "].concat();
        assert_eq!(
            staging
                .accept_manifest(&tampered, &info(&bytes), TargetOs::Linux)
                .unwrap_err()
                .code,
            "snapshot_part_corrupt"
        );
        fs::write(staging.part_path("blob-pack-0001"), [0u8; 16]).unwrap();

        // Same part, same bytes: kept.
        let mut same = manifest();
        same.snapshot_id = "7f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21".to_string();
        let bytes = serde_json::to_vec(&same).unwrap();
        staging
            .accept_manifest(&bytes, &info(&bytes), TargetOs::Linux)
            .unwrap();
        assert!(staging.part_path("blob-pack-0001").is_file());

        // Same id, other bytes: dropped.
        let mut changed = same.clone();
        changed.parts[0].sha256 = SHA_B.to_string();
        let bytes = serde_json::to_vec(&changed).unwrap();
        staging
            .accept_manifest(&bytes, &info(&bytes), TargetOs::Linux)
            .unwrap();
        assert!(!staging.part_path("blob-pack-0001").exists());
        assert_eq!(
            staging.stored_manifest(TargetOs::Linux).unwrap().unwrap(),
            changed
        );
    }
}
