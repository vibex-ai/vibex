//! Blob packs: deduplicated overlay blobs, one zstd frame per blob, rolled
//! into immutable parts of at most `blob_pack_max_bytes`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use vibex_core::workspace_snapshot::{
    SnapshotBlobIndexEntry, SnapshotPartKind, SnapshotPartRef, WorkspaceSnapshotManifest,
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
    blobs: HashMap<String, BlobLocation>,
}

impl PartStore {
    /// Verifies every part's size and SHA-256 before anything is restored.
    pub(crate) fn open(
        parts_dir: &Path,
        manifest: &WorkspaceSnapshotManifest,
    ) -> VibexResult<Self> {
        let mut blobs = HashMap::new();
        for part in &manifest.parts {
            validate_part_id(&part.part_id)?;
            let path = parts_dir.join(&part.part_id);
            let (sha256, size) = hash_file(&path)?;
            if sha256 != part.sha256 || size != part.size {
                return Err(VibexError::validation(
                    "snapshot_part_corrupt",
                    "workspace snapshot part does not match its manifest hash",
                )
                .with_diagnostic("partId", part.part_id.clone()));
            }
            if part.kind == SnapshotPartKind::BlobPack {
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
                    blobs.insert(
                        entry.sha256.clone(),
                        BlobLocation {
                            part_path: path.clone(),
                            offset: entry.offset,
                            len: entry.len,
                            size: entry.size,
                        },
                    );
                }
            }
        }
        Ok(Self {
            parts_dir: parts_dir.to_path_buf(),
            blobs,
        })
    }

    pub(crate) fn part_path(&self, part_id: &str) -> VibexResult<PathBuf> {
        validate_part_id(part_id)?;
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
        let location = self.blobs.get(sha256).ok_or_else(|| {
            VibexError::validation(
                "snapshot_blob_missing",
                "workspace snapshot blob is missing from every blob pack",
            )
            .with_diagnostic("sha256", sha256.to_string())
        })?;
        let mut file = File::open(&location.part_path)
            .map_err(|error| io_error("snapshot_part_missing", &location.part_path, &error))?;
        file.seek(SeekFrom::Start(location.offset))
            .map_err(|error| io_error("snapshot_part_missing", &location.part_path, &error))?;
        let mut frame = vec![0u8; usize::try_from(location.len).unwrap_or(usize::MAX)];
        file.read_exact(&mut frame)
            .map_err(|error| io_error("snapshot_part_corrupt", &location.part_path, &error))?;
        let capacity = usize::try_from(location.size).unwrap_or(usize::MAX);
        let content = zstd::bulk::decompress(&frame, capacity).map_err(|error| {
            VibexError::validation(
                "snapshot_part_corrupt",
                "workspace snapshot blob is corrupt",
            )
            .with_diagnostic("sha256", sha256.to_string())
            .with_diagnostic("error", error.to_string())
        })?;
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
