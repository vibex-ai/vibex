//! Blob packs: deduplicated overlay blobs, one zstd frame per blob, rolled
//! into immutable parts of at most `blob_pack_max_bytes`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use vibex_core::workspace_snapshot::{
    SnapshotBlobIndexEntry, SnapshotFileKind, SnapshotPartKind, SnapshotPartRef,
    WorkspaceSnapshotManifest,
};
use vibex_core::{VibexError, VibexResult};

use crate::fsutil::{hex, io_error, sha256_hex};

const ZSTD_LEVEL: i32 = 3;

/// Validates a part id: it names a file under `parts/`.
pub(crate) fn validate_part_id(part_id: &str) -> VibexResult<()> {
    let valid = !part_id.is_empty()
        && part_id.len() <= 64
        && part_id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(VibexError::validation(
            "snapshot_manifest_invalid",
            "workspace snapshot part id is invalid",
        )
        .with_diagnostic("partId", part_id.to_string()))
    }
}

pub(crate) fn chunk_count(size: u64, chunk_bytes: u64) -> u64 {
    size.div_ceil(chunk_bytes.max(1)).max(1)
}

struct OpenPart {
    part_id: String,
    path: PathBuf,
    writer: BufWriter<File>,
    hasher: Sha256,
    size: u64,
    index: Vec<SnapshotBlobIndexEntry>,
}

pub(crate) struct BlobPackWriter {
    parts_dir: PathBuf,
    max_part_bytes: u64,
    chunk_bytes: u64,
    current: Option<OpenPart>,
    finished: Vec<SnapshotPartRef>,
    seen: HashSet<String>,
    next_part: u32,
}

impl BlobPackWriter {
    pub(crate) fn new(parts_dir: &Path, max_part_bytes: u64, chunk_bytes: u64) -> Self {
        Self {
            parts_dir: parts_dir.to_path_buf(),
            max_part_bytes,
            chunk_bytes,
            current: None,
            finished: Vec::new(),
            seen: HashSet::new(),
            next_part: 1,
        }
    }

    /// Adds a blob unless one with the same hash is already packed.
    pub(crate) fn add(&mut self, sha256: &str, content: &[u8]) -> VibexResult<()> {
        if !self.seen.insert(sha256.to_string()) {
            return Ok(());
        }
        let frame = zstd::bulk::compress(content, ZSTD_LEVEL).map_err(|error| {
            VibexError::process(
                "snapshot_compress_failed",
                "failed to compress a snapshot blob",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let frame_len = frame.len() as u64;
        if self
            .current
            .as_ref()
            .is_some_and(|part| part.size > 0 && part.size + frame_len > self.max_part_bytes)
        {
            self.finish_current()?;
        }
        if self.current.is_none() {
            let part_id = format!("blob-pack-{:04}", self.next_part);
            self.next_part += 1;
            let path = self.parts_dir.join(&part_id);
            let file = File::create(&path)
                .map_err(|error| io_error("snapshot_write_failed", &path, &error))?;
            self.current = Some(OpenPart {
                part_id,
                path,
                writer: BufWriter::new(file),
                hasher: Sha256::new(),
                size: 0,
                index: Vec::new(),
            });
        }
        let Some(part) = self.current.as_mut() else {
            return Ok(());
        };
        part.writer
            .write_all(&frame)
            .map_err(|error| io_error("snapshot_write_failed", &part.path, &error))?;
        part.hasher.update(&frame);
        part.index.push(SnapshotBlobIndexEntry {
            sha256: sha256.to_string(),
            offset: part.size,
            len: frame_len,
            size: content.len() as u64,
        });
        part.size += frame_len;
        Ok(())
    }

    fn finish_current(&mut self) -> VibexResult<()> {
        let Some(mut part) = self.current.take() else {
            return Ok(());
        };
        part.writer
            .flush()
            .map_err(|error| io_error("snapshot_write_failed", &part.path, &error))?;
        self.finished.push(SnapshotPartRef {
            part_id: part.part_id,
            kind: SnapshotPartKind::BlobPack,
            sha256: hex(&part.hasher.finalize()),
            size: part.size,
            chunk_bytes: self.chunk_bytes,
            chunk_count: chunk_count(part.size, self.chunk_bytes),
            blob_index: part.index,
        });
        Ok(())
    }

    pub(crate) fn finish(mut self) -> VibexResult<Vec<SnapshotPartRef>> {
        self.finish_current()?;
        Ok(self.finished)
    }
}

/// Streams a file through SHA-256.
pub(crate) fn hash_file(path: &Path) -> VibexResult<(String, u64)> {
    let mut file =
        File::open(path).map_err(|error| io_error("snapshot_part_missing", path, &error))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| io_error("snapshot_part_missing", path, &error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    Ok((hex(&hasher.finalize()), size))
}

struct BlobLocation {
    part_path: PathBuf,
    offset: u64,
    len: u64,
    size: u64,
}

/// Verified, read-only view of a snapshot's parts.
pub(crate) struct PartStore {
    parts_dir: PathBuf,
    parts: HashMap<String, SnapshotPartKind>,
    blobs: HashMap<String, BlobLocation>,
}

fn restore_limit_exceeded(limit: &'static str) -> VibexError {
    VibexError::validation(
        "snapshot_limit_exceeded",
        "workspace snapshot exceeds a restore limit",
    )
    .with_diagnostic("limit", limit)
}

fn blob_missing(sha256: &str) -> VibexError {
    VibexError::validation(
        "snapshot_blob_missing",
        "workspace snapshot blob is missing from every blob pack",
    )
    .with_diagnostic("sha256", sha256.to_string())
}

/// Largest zstd frame a blob of `size` bytes can compress to.
fn max_frame_len(size: u64) -> u64 {
    usize::try_from(size)
        .map(|size| zstd::zstd_safe::compress_bound(size) as u64)
        .unwrap_or(u64::MAX)
}

/// Where a deduplicated blob lives according to the manifest alone.
struct DeclaredBlob {
    part_id: String,
    offset: u64,
    len: u64,
    size: u64,
}

/// Checks every size and count a manifest declares against its capped
/// limits, without touching the filesystem: file count, part and bundle
/// sizes, blob index bounds, per-blob sizes and frame lengths, and the total
/// bytes restore would write (counting every entry that shares a
/// deduplicated blob). Every file entry must name a blob some pack carries.
///
/// A receiver runs this on an untrusted manifest before it downloads a single
/// part, and [`PartStore::open`] runs it again before restore.
pub(crate) fn check_manifest_limits(manifest: &WorkspaceSnapshotManifest) -> VibexResult<()> {
    declared_blobs(manifest).map(drop)
}

fn declared_blobs(
    manifest: &WorkspaceSnapshotManifest,
) -> VibexResult<HashMap<String, DeclaredBlob>> {
    let limits = manifest.limits.capped();
    let file_count: usize = manifest.files.iter().map(|root| root.entries.len()).sum();
    if file_count as u64 > limits.max_file_count {
        return Err(restore_limit_exceeded("file_count"));
    }
    // A single blob larger than `blob_pack_max_bytes` gets a part of its own.
    let max_blob_pack_bytes = limits
        .blob_pack_max_bytes
        .max(max_frame_len(limits.max_file_bytes));
    let mut part_ids = HashSet::new();
    let mut blobs = HashMap::new();
    for part in &manifest.parts {
        validate_part_id(&part.part_id)?;
        let max_part_bytes = match part.kind {
            SnapshotPartKind::GitBundle => limits.max_bundle_bytes,
            SnapshotPartKind::BlobPack => max_blob_pack_bytes,
        };
        if part.size > max_part_bytes {
            return Err(restore_limit_exceeded(match part.kind {
                SnapshotPartKind::GitBundle => "bundle_bytes",
                SnapshotPartKind::BlobPack => "blob_pack_bytes",
            })
            .with_diagnostic("partId", part.part_id.clone()));
        }
        if !part_ids.insert(part.part_id.as_str()) {
            return Err(VibexError::validation(
                "snapshot_manifest_invalid",
                "workspace snapshot part id is duplicated",
            )
            .with_diagnostic("partId", part.part_id.clone()));
        }
        if part.kind != SnapshotPartKind::BlobPack {
            continue;
        }
        for entry in &part.blob_index {
            if entry
                .offset
                .checked_add(entry.len)
                .is_none_or(|end| end > part.size)
            {
                return Err(VibexError::validation(
                    "snapshot_part_corrupt",
                    "workspace snapshot blob index points outside its part",
                )
                .with_diagnostic("partId", part.part_id.clone()));
            }
            if entry.size > limits.max_file_bytes {
                return Err(restore_limit_exceeded("file_bytes")
                    .with_diagnostic("sha256", entry.sha256.clone()));
            }
            if entry.len > max_frame_len(entry.size) {
                return Err(VibexError::validation(
                    "snapshot_part_corrupt",
                    "workspace snapshot blob frame is larger than its content allows",
                )
                .with_diagnostic("partId", part.part_id.clone()));
            }
            blobs.insert(
                entry.sha256.clone(),
                DeclaredBlob {
                    part_id: part.part_id.clone(),
                    offset: entry.offset,
                    len: entry.len,
                    size: entry.size,
                },
            );
        }
    }
    // Bound what restore writes, not what it stores: blobs are
    // deduplicated, so sum every file entry that references one (as the
    // packer does before deduplication). Every blob must exist before
    // anything touches the target.
    let mut total_bytes = 0u64;
    for entry in manifest
        .files
        .iter()
        .flat_map(|root| &root.entries)
        .filter(|entry| entry.kind != SnapshotFileKind::Symlink)
    {
        let location = blobs
            .get(&entry.sha256)
            .ok_or_else(|| blob_missing(&entry.sha256))?;
        total_bytes = total_bytes.saturating_add(location.size);
        if total_bytes > limits.max_total_bytes {
            return Err(restore_limit_exceeded("total_bytes"));
        }
    }
    Ok(blobs)
}

impl PartStore {
    /// Verifies every part's size and SHA-256 before anything is restored,
    /// after [`check_manifest_limits`] bounded every size the manifest
    /// declares, so a crafted manifest cannot make restore allocate or read
    /// unbounded amounts.
    pub(crate) fn open(
        parts_dir: &Path,
        manifest: &WorkspaceSnapshotManifest,
    ) -> VibexResult<Self> {
        let declared = declared_blobs(manifest)?;
        let mut parts = HashMap::new();
        for part in &manifest.parts {
            let path = parts_dir.join(&part.part_id);
            // Cheap pre-check before streaming the hash: a part must be a
            // regular file (never a symlink) of exactly its declared size.
            let metadata = fs::symlink_metadata(&path)
                .map_err(|error| io_error("snapshot_part_missing", &path, &error))?;
            if !metadata.is_file() || metadata.len() != part.size {
                return Err(VibexError::validation(
                    "snapshot_part_corrupt",
                    "workspace snapshot part is not a regular file of its manifest size",
                )
                .with_diagnostic("partId", part.part_id.clone()));
            }
            let (sha256, size) = hash_file(&path)?;
            if sha256 != part.sha256 || size != part.size {
                return Err(VibexError::validation(
                    "snapshot_part_corrupt",
                    "workspace snapshot part does not match its manifest hash",
                )
                .with_diagnostic("partId", part.part_id.clone()));
            }
            parts.insert(part.part_id.clone(), part.kind);
        }
        let blobs = declared
            .into_iter()
            .map(|(sha256, blob)| {
                (
                    sha256,
                    BlobLocation {
                        part_path: parts_dir.join(&blob.part_id),
                        offset: blob.offset,
                        len: blob.len,
                        size: blob.size,
                    },
                )
            })
            .collect();
        Ok(Self {
            parts_dir: parts_dir.to_path_buf(),
            parts,
            blobs,
        })
    }

    /// Path of a git bundle part that [`PartStore::open`] verified.
    pub(crate) fn bundle_path(&self, part_id: &str) -> VibexResult<PathBuf> {
        validate_part_id(part_id)?;
        if self.parts.get(part_id) != Some(&SnapshotPartKind::GitBundle) {
            return Err(VibexError::validation(
                "snapshot_manifest_invalid",
                "workspace snapshot bundle part is not a listed git bundle",
            )
            .with_diagnostic("partId", part_id.to_string()));
        }
        let path = self.parts_dir.join(part_id);
        if !path.is_file() {
            return Err(VibexError::validation(
                "snapshot_part_missing",
                "workspace snapshot part is missing",
            )
            .with_diagnostic("partId", part_id.to_string()));
        }
        Ok(path)
    }

    /// Reads and verifies one blob.
    pub(crate) fn read_blob(&self, sha256: &str) -> VibexResult<Vec<u8>> {
        let location = self.blobs.get(sha256).ok_or_else(|| blob_missing(sha256))?;
        let mut file = File::open(&location.part_path)
            .map_err(|error| io_error("snapshot_part_missing", &location.part_path, &error))?;
        file.seek(SeekFrom::Start(location.offset))
            .map_err(|error| io_error("snapshot_part_missing", &location.part_path, &error))?;
        let mut frame = vec![0u8; usize::try_from(location.len).unwrap_or(usize::MAX)];
        file.read_exact(&mut frame)
            .map_err(|error| io_error("snapshot_part_corrupt", &location.part_path, &error))?;
        // Stream-decode at most `size + 1` bytes: the buffer grows with the
        // real output instead of being preallocated from the manifest claim.
        let corrupt = |error: std::io::Error| {
            VibexError::validation(
                "snapshot_part_corrupt",
                "workspace snapshot blob is corrupt",
            )
            .with_diagnostic("sha256", sha256.to_string())
            .with_diagnostic("error", error.to_string())
        };
        let mut decoder =
            zstd::stream::read::Decoder::with_buffer(frame.as_slice()).map_err(corrupt)?;
        decoder.window_log_max(27).map_err(corrupt)?;
        let mut content = Vec::new();
        decoder
            .take(location.size.saturating_add(1))
            .read_to_end(&mut content)
            .map_err(corrupt)?;
        if content.len() as u64 != location.size || sha256_hex(&content) != sha256 {
            return Err(VibexError::validation(
                "snapshot_part_corrupt",
                "workspace snapshot blob does not match its hash",
            )
            .with_diagnostic("sha256", sha256.to_string()));
        }
        Ok(content)
    }
}

/// Removes a partially written snapshot output directory.
pub(crate) fn discard_output(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::PathStyle;
    use vibex_core::workspace_snapshot::{
        SnapshotExclusionSummary, SnapshotFileEntry, SnapshotFileOrigin, SnapshotLimits,
        SnapshotRootFiles, SnapshotSource, WORKSPACE_SNAPSHOT_SCHEMA_V1,
    };

    fn packed(dir: &Path, content: &[u8]) -> (WorkspaceSnapshotManifest, String) {
        let sha256 = sha256_hex(content);
        let mut writer = BlobPackWriter::new(dir, 1024, 512);
        writer.add(&sha256, content).unwrap();
        let manifest = WorkspaceSnapshotManifest {
            schema: WORKSPACE_SNAPSHOT_SCHEMA_V1.to_string(),
            snapshot_id: "00000000-0000-4000-8000-000000000000".to_string(),
            created_at_ms: 0,
            source: SnapshotSource {
                runtime_identity_key: None,
                project_id: None,
                path_style: PathStyle::Posix,
                roots: Vec::new(),
            },
            git: None,
            files: Vec::new(),
            parts: writer.finish().unwrap(),
            exclusions: SnapshotExclusionSummary::default(),
            secret_findings: Vec::new(),
            limits: SnapshotLimits::port(),
        };
        (manifest, sha256)
    }

    #[test]
    fn declared_blob_sizes_are_bounded_and_never_trusted_for_allocation() {
        let temp = tempfile::tempdir().unwrap();
        // Incompressible bytes, so the frame is longer than any compression
        // of a much smaller claimed size.
        let mut state = 0x2545_f491_u32;
        let content: Vec<u8> = (0..4096)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state.to_le_bytes()[0]
            })
            .collect();
        let (manifest, sha256) = packed(temp.path(), &content);
        let store = PartStore::open(temp.path(), &manifest).unwrap();
        assert_eq!(store.read_blob(&sha256).unwrap(), content);

        // Above the hard per-file ceiling: refused when the store opens.
        let mut huge = manifest.clone();
        huge.limits.max_file_bytes = u64::MAX;
        huge.parts[0].blob_index[0].size = u64::MAX;
        let error = PartStore::open(temp.path(), &huge).err().unwrap();
        assert_eq!(error.code, "snapshot_limit_exceeded");

        // Within the ceiling but wrong either way: corrupt, decoded output
        // is bounded by the claim plus one byte.
        for claimed in [content.len() as u64 - 1, 200 << 20] {
            let mut lying = manifest.clone();
            lying.parts[0].blob_index[0].size = claimed;
            let store = PartStore::open(temp.path(), &lying).unwrap();
            assert_eq!(
                store.read_blob(&sha256).unwrap_err().code,
                "snapshot_part_corrupt",
                "{claimed}"
            );
        }

        // A frame longer than any compression of the claimed size is corrupt.
        let mut long_frame = manifest.clone();
        long_frame.parts[0].blob_index[0].size = 0;
        assert_eq!(
            PartStore::open(temp.path(), &long_frame)
                .err()
                .unwrap()
                .code,
            "snapshot_part_corrupt"
        );

        // A blob pack can never serve as the git bundle.
        let part_id = manifest.parts[0].part_id.clone();
        assert_eq!(
            store.bundle_path(&part_id).unwrap_err().code,
            "snapshot_manifest_invalid"
        );
    }

    fn entry(rel_path: &str, kind: SnapshotFileKind, sha256: &str, size: u64) -> SnapshotFileEntry {
        SnapshotFileEntry {
            rel_path: rel_path.to_string(),
            kind,
            size,
            sha256: sha256.to_string(),
            origin: SnapshotFileOrigin::Untracked,
            link_target: (kind == SnapshotFileKind::Symlink).then(|| "target".to_string()),
        }
    }

    #[test]
    fn total_bytes_count_every_entry_sharing_a_deduplicated_blob() {
        let temp = tempfile::tempdir().unwrap();
        let content = vec![0u8; 4096];
        let (mut manifest, sha256) = packed(temp.path(), &content);
        manifest.limits.max_total_bytes = 3 * 4096;
        let size = content.len() as u64;
        let root = |count: usize| SnapshotRootFiles {
            root_id: "primary".to_string(),
            entries: (0..count)
                .map(|index| {
                    entry(
                        &format!("copy-{index}"),
                        SnapshotFileKind::File,
                        &sha256,
                        size,
                    )
                })
                // Symlinks are written from their target, never from a blob.
                .chain([entry(
                    "link",
                    SnapshotFileKind::Symlink,
                    "0".repeat(64).as_str(),
                    6,
                )])
                .collect(),
            deletions: Vec::new(),
        };

        // One stored blob written three times fits the cap exactly.
        manifest.files = vec![root(3)];
        PartStore::open(temp.path(), &manifest).unwrap();

        // A fourth reference writes past it although only one blob is stored.
        manifest.files = vec![root(4)];
        let error = PartStore::open(temp.path(), &manifest).err().unwrap();
        assert_eq!(error.code, "snapshot_limit_exceeded");
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "limit" && diagnostic.value == "total_bytes")
        );

        // Many references spread across roots are summed together.
        manifest.files = vec![
            root(2),
            SnapshotRootFiles {
                root_id: "wt".to_string(),
                ..root(2)
            },
        ];
        assert_eq!(
            PartStore::open(temp.path(), &manifest).err().unwrap().code,
            "snapshot_limit_exceeded"
        );

        // A file entry whose blob is in no pack fails before any write.
        manifest.files = vec![SnapshotRootFiles {
            root_id: "primary".to_string(),
            entries: vec![entry("missing", SnapshotFileKind::Exec, &"f".repeat(64), 1)],
            deletions: Vec::new(),
        }];
        assert_eq!(
            PartStore::open(temp.path(), &manifest).err().unwrap().code,
            "snapshot_blob_missing"
        );
    }

    #[test]
    fn parts_must_be_regular_files_of_their_declared_size() {
        let temp = tempfile::tempdir().unwrap();
        let (manifest, _) = packed(temp.path(), b"hello");
        let part_path = temp.path().join(&manifest.parts[0].part_id);
        PartStore::open(temp.path(), &manifest).unwrap();

        let original = fs::read(&part_path).unwrap();
        let mut grown = original.clone();
        grown.push(0);
        fs::write(&part_path, &grown).unwrap();
        assert_eq!(
            PartStore::open(temp.path(), &manifest).err().unwrap().code,
            "snapshot_part_corrupt"
        );

        fs::remove_file(&part_path).unwrap();
        assert_eq!(
            PartStore::open(temp.path(), &manifest).err().unwrap().code,
            "snapshot_part_missing"
        );

        // A symlink to a byte-identical part is still refused.
        let real = temp.path().join("elsewhere");
        fs::write(&real, &original).unwrap();
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real, &part_path).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real, &part_path).is_ok();
        if linked {
            assert_eq!(
                PartStore::open(temp.path(), &manifest).err().unwrap().code,
                "snapshot_part_corrupt"
            );
        }
    }

    #[test]
    fn rejects_zstd_frame_exceeding_window_log_max() {
        let temp = tempfile::tempdir().unwrap();
        let content = b"window log bound test payload";
        let sha256 = sha256_hex(content);

        // Build a valid zstd frame whose header declares a 2^28 (256 MiB)
        // decompression window (> window_log_max(27) = 128 MiB).
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), ZSTD_LEVEL).unwrap();
        encoder.long_distance_matching(true).unwrap();
        encoder.window_log(28).unwrap();
        encoder.write_all(content).unwrap();
        let frame = encoder.finish().unwrap();

        // Confirm the frame is valid zstd when decoded with a larger window limit.
        let mut permissive = zstd::stream::read::Decoder::with_buffer(frame.as_slice()).unwrap();
        permissive.window_log_max(28).unwrap();
        let mut decoded = Vec::new();
        permissive.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded, content);

        let part_id = "blob-pack-0001".to_string();
        let part_path = temp.path().join(&part_id);
        fs::write(&part_path, &frame).unwrap();
        let manifest = WorkspaceSnapshotManifest {
            schema: WORKSPACE_SNAPSHOT_SCHEMA_V1.to_string(),
            snapshot_id: "00000000-0000-4000-8000-000000000000".to_string(),
            created_at_ms: 0,
            source: SnapshotSource {
                runtime_identity_key: None,
                project_id: None,
                path_style: PathStyle::Posix,
                roots: Vec::new(),
            },
            git: None,
            files: Vec::new(),
            parts: vec![SnapshotPartRef {
                part_id,
                kind: SnapshotPartKind::BlobPack,
                sha256: sha256_hex(&frame),
                size: frame.len() as u64,
                chunk_bytes: 512,
                chunk_count: chunk_count(frame.len() as u64, 512),
                blob_index: vec![SnapshotBlobIndexEntry {
                    sha256: sha256.clone(),
                    offset: 0,
                    len: frame.len() as u64,
                    size: content.len() as u64,
                }],
            }],
            exclusions: SnapshotExclusionSummary::default(),
            secret_findings: Vec::new(),
            limits: SnapshotLimits::port(),
        };

        let store = PartStore::open(temp.path(), &manifest).unwrap();
        let err = store
            .read_blob(&sha256)
            .expect_err("zstd frame requiring window_log > 27 must be rejected");
        assert_eq!(err.code, "snapshot_part_corrupt");
    }
}
