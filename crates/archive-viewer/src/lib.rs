//! Authoritative bounded archive inspector & safe workspace extractor (`vibex-archive-viewer`).
//!
//! Supports `.zip`, `.jar`, `.apk`, `.whl`, `.vbxpkg`, `.tar`, `.tgz`, `.tar.gz`,
//! `.gz`, `.tbz2`, `.tar.bz2`, `.bz2`, `.tzst`, `.tar.zst`, and `.zst` using
//! published `crates.io` codecs already pinned in the workspace (`zip`, `tar`,
//! `flate2`, `bzip2`, `zstd`).
//!
//! # Security & Resource Bounds
//! - Enforces workspace path confinement via [`vibex_fs::WorkspaceFileService`].
//! - Caps container size (`<= 512 MiB`), indexed entries (`<= 10,000`), single
//!   entry preview (`<= 8 MiB`), total extraction (`<= 256 MiB`), and Zip-bomb
//!   compression ratio (`<= 100:1` beyond 1 MiB grace).
//! - Rejects path traversal (`..`, absolute paths, Windows drive letters, NUL
//!   bytes) and never extracts symlinks or device nodes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use bzip2::read::BzDecoder;
use flate2::read::GzDecoder;
use lzma_rust2::XzReader;
use sevenz_rust2::{ArchiveReader as SevenZReader, Password as SevenZPassword};
use vibex_core::{
    ARCHIVE_RATIO_GRACE_BYTES, ARCHIVE_SESSION_IDLE_TIMEOUT_SECS, ArchiveDocumentSnapshot,
    ArchiveEntryKind, ArchiveEntryMeta, ArchiveEntryPreview, ArchiveEntryPreviewKind,
    ArchiveFormat, ArchiveSessionId, ExtractArchiveRequest, ExtractArchiveResult,
    MAX_ARCHIVE_COMPRESSION_RATIO, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_ENTRY_PREVIEW_BYTES,
    MAX_ARCHIVE_EXTRACT_TOTAL_BYTES, MAX_ARCHIVE_HEX_PREVIEW_BYTES, MAX_ARCHIVE_SESSIONS,
    MAX_ARCHIVE_SOURCE_BYTES, MAX_ARCHIVE_TEXT_PREVIEW_BYTES, OpenArchiveSessionRequest,
    ReadArchiveEntryRequest, RemoteArchiveAction, VibexError, VibexResult, WorkspaceId,
    sanitize_archive_entry_path,
};
use vibex_fs::WorkspaceFileService;
use zip::ZipArchive;

const ARCHIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(ARCHIVE_SESSION_IDLE_TIMEOUT_SECS);
/// Caps XZ decoder dictionary RAM (128 MiB) to defend against adversarial headers.
const XZ_DECODER_MEM_LIMIT_KB: u32 = 128 * 1024;

/// Resolves a `WorkspaceId` to its canonical root path for path confinement.
pub type WorkspaceRootResolver = Arc<dyn Fn(&WorkspaceId) -> Option<PathBuf> + Send + Sync>;

struct ActiveArchiveSession {
    source_path: PathBuf,
    workspace_root: Option<PathBuf>,
    snapshot: ArchiveDocumentSnapshot,
    /// Maps normalized safe path -> original archive index (for ZIP O(1) lookup).
    zip_index_map: BTreeMap<String, usize>,
    last_accessed: Instant,
}

#[derive(Default)]
pub struct ArchiveService {
    workspace_resolver: Option<WorkspaceRootResolver>,
    sessions: Mutex<BTreeMap<ArchiveSessionId, ActiveArchiveSession>>,
}

impl ArchiveService {
    pub fn new(workspace_resolver: Option<WorkspaceRootResolver>) -> Self {
        Self {
            workspace_resolver,
            sessions: Mutex::new(BTreeMap::new()),
        }
    }

    fn resolve_target_path(
        &self,
        workspace_id: Option<&WorkspaceId>,
        raw_path: &str,
    ) -> VibexResult<(PathBuf, Option<PathBuf>, String, String)> {
        if let Some(ws_id) = workspace_id {
            let resolver = self.workspace_resolver.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "archive_workspace_resolver_missing",
                    "workspace resolution is unavailable on this archive service",
                )
            })?;
            let root = resolver(ws_id).ok_or_else(|| {
                VibexError::storage(
                    "workspace_not_found",
                    format!("workspace {} does not exist", ws_id.as_str()),
                )
            })?;
            let fs_service = WorkspaceFileService::new(&root, ws_id.clone())?;
            let resolved = fs_service.resolve_existing_path(ws_id, raw_path)?;
            let normalized = raw_path.replace('\\', "/");
            let title = Path::new(&normalized)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&normalized)
                .to_string();
            Ok((resolved, Some(root), normalized, title))
        } else {
            let canonical = std::fs::canonicalize(Path::new(raw_path)).map_err(|err| {
                VibexError::storage(
                    "archive_source_not_found",
                    format!("failed to resolve local archive file: {err}"),
                )
            })?;
            let normalized = raw_path.replace('\\', "/");
            let title = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&normalized)
                .to_string();
            Ok((canonical, None, normalized, title))
        }
    }

    fn evict_stale_locked(sessions: &mut BTreeMap<ArchiveSessionId, ActiveArchiveSession>) {
        let now = Instant::now();
        sessions.retain(|_, s| now.duration_since(s.last_accessed) < ARCHIVE_IDLE_TIMEOUT);
        while sessions.len() >= MAX_ARCHIVE_SESSIONS {
            let oldest = sessions
                .iter()
                .min_by_key(|(_, s)| s.last_accessed)
                .map(|(id, _)| id.clone());
            if let Some(id) = oldest {
                sessions.remove(&id);
            } else {
                break;
            }
        }
    }

    pub fn open_session(
        &self,
        req: OpenArchiveSessionRequest,
    ) -> VibexResult<ArchiveDocumentSnapshot> {
        let (resolved, workspace_root, display_path, title) =
            self.resolve_target_path(req.workspace_id.as_ref(), &req.path)?;
        let metadata = std::fs::metadata(&resolved).map_err(|err| {
            VibexError::storage(
                "archive_stat_failed",
                format!("failed to read archive metadata: {err}"),
            )
        })?;
        if !metadata.is_file() {
            return Err(VibexError::validation(
                "archive_not_a_file",
                "archive path must point to a regular file",
            ));
        }
        let file_size_bytes = metadata.len();
        if file_size_bytes > MAX_ARCHIVE_SOURCE_BYTES {
            return Err(VibexError::validation(
                "archive_source_too_large",
                format!(
                    "archive size ({file_size_bytes} bytes) exceeds {} MiB limit",
                    MAX_ARCHIVE_SOURCE_BYTES / (1024 * 1024)
                ),
            ));
        }

        let format = detect_archive_format(&resolved, &display_path)?;
        let session_id = ArchiveSessionId::new();
        let (entries, total_entries, truncated_entries, total_uncompressed_bytes, zip_index_map) =
            index_archive(&resolved, format, file_size_bytes)?;

        let snapshot = ArchiveDocumentSnapshot {
            session_id: session_id.clone(),
            workspace_id: req.workspace_id,
            path: display_path,
            title,
            format,
            file_size_bytes,
            total_entries,
            truncated_entries,
            total_uncompressed_bytes,
            can_extract_to_workspace: workspace_root.is_some(),
            entries,
        };

        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::evict_stale_locked(&mut sessions);
        sessions.insert(
            session_id,
            ActiveArchiveSession {
                source_path: resolved,
                workspace_root,
                snapshot: snapshot.clone(),
                zip_index_map,
                last_accessed: Instant::now(),
            },
        );
        Ok(snapshot)
    }

    pub fn read_entry(&self, req: ReadArchiveEntryRequest) -> VibexResult<ArchiveEntryPreview> {
        let entry_path = sanitize_archive_entry_path(&req.entry_path).ok_or_else(|| {
            VibexError::validation(
                "archive_entry_path_invalid",
                "archive entry path is empty or contains unsafe path traversal segments",
            )
        })?;
        let max_bytes = req
            .max_bytes
            .unwrap_or(MAX_ARCHIVE_ENTRY_PREVIEW_BYTES)
            .clamp(1024, MAX_ARCHIVE_ENTRY_PREVIEW_BYTES);

        let (source_path, format, file_size_bytes, entry_meta, zip_index) = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
                VibexError::conflict(
                    "archive_session_not_found",
                    format!("archive session {} was closed or evicted", req.session_id),
                )
            })?;
            session.last_accessed = Instant::now();
            let meta = session
                .snapshot
                .entries
                .iter()
                .find(|entry| entry.path == entry_path)
                .cloned()
                .ok_or_else(|| {
                    VibexError::storage(
                        "archive_entry_not_found",
                        format!("entry `{entry_path}` was not found in archive"),
                    )
                })?;
            (
                session.source_path.clone(),
                session.snapshot.format,
                session.snapshot.file_size_bytes,
                meta,
                session.zip_index_map.get(&entry_path).copied(),
            )
        };

        if entry_meta.kind == ArchiveEntryKind::Directory {
            return Ok(ArchiveEntryPreview {
                session_id: req.session_id,
                entry_path,
                kind: ArchiveEntryPreviewKind::Directory,
                size_bytes: 0,
                truncated: false,
                language: None,
                encoding: None,
                text_content: None,
                image_mime: None,
                image_base64: None,
                hex_preview: None,
                detail: Some("Directory entry".to_string()),
            });
        }
        if entry_meta.kind == ArchiveEntryKind::Symlink {
            return Ok(ArchiveEntryPreview {
                session_id: req.session_id,
                entry_path,
                kind: ArchiveEntryPreviewKind::BinaryHex,
                size_bytes: entry_meta.uncompressed_size,
                truncated: false,
                language: None,
                encoding: None,
                text_content: None,
                image_mime: None,
                image_base64: None,
                hex_preview: None,
                detail: Some(
                    "Symbolic link entries are displayed read-only and skipped on extract"
                        .to_string(),
                ),
            });
        }
        if entry_meta.is_encrypted {
            return Ok(ArchiveEntryPreview {
                session_id: req.session_id,
                entry_path,
                kind: ArchiveEntryPreviewKind::Encrypted,
                size_bytes: entry_meta.uncompressed_size,
                truncated: false,
                language: None,
                encoding: None,
                text_content: None,
                image_mime: None,
                image_base64: None,
                hex_preview: None,
                detail: Some(
                    "Password-protected archive entries cannot be previewed directly".to_string(),
                ),
            });
        }

        let is_image = image_mime_for_path(&entry_path).is_some();
        let read_cap = if is_image {
            max_bytes
        } else {
            max_bytes.min(MAX_ARCHIVE_TEXT_PREVIEW_BYTES + 1)
        };

        if let Some(mime) = image_mime_for_path(&entry_path)
            && entry_meta.uncompressed_size > max_bytes as u64
        {
            return Ok(ArchiveEntryPreview {
                session_id: req.session_id,
                entry_path,
                kind: ArchiveEntryPreviewKind::TooLarge,
                size_bytes: entry_meta.uncompressed_size,
                truncated: true,
                language: None,
                encoding: None,
                text_content: None,
                image_mime: Some(mime.to_string()),
                image_base64: None,
                hex_preview: None,
                detail: Some(format!(
                    "Image entry exceeds {} MiB inline preview limit",
                    max_bytes / (1024 * 1024)
                )),
            });
        }

        let (bytes, reached_cap) = read_entry_bytes_bounded(
            &source_path,
            format,
            file_size_bytes,
            &entry_path,
            zip_index,
            read_cap,
        )?;

        let actual_size = if entry_meta.uncompressed_size > 0 {
            entry_meta.uncompressed_size
        } else {
            bytes.len() as u64
        };

        if let Some(mime) = image_mime_for_path(&entry_path) {
            if reached_cap {
                return Ok(ArchiveEntryPreview {
                    session_id: req.session_id,
                    entry_path,
                    kind: ArchiveEntryPreviewKind::TooLarge,
                    size_bytes: actual_size,
                    truncated: true,
                    language: None,
                    encoding: None,
                    text_content: None,
                    image_mime: Some(mime.to_string()),
                    image_base64: None,
                    hex_preview: None,
                    detail: Some("Image entry exceeds inline preview byte budget".to_string()),
                });
            }
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            return Ok(ArchiveEntryPreview {
                session_id: req.session_id,
                entry_path,
                kind: ArchiveEntryPreviewKind::Image,
                size_bytes: bytes.len() as u64,
                truncated: false,
                language: None,
                encoding: None,
                text_content: None,
                image_mime: Some(mime.to_string()),
                image_base64: Some(encoded),
                hex_preview: None,
                detail: None,
            });
        }

        let text_slice = &bytes[..bytes.len().min(MAX_ARCHIVE_TEXT_PREVIEW_BYTES)];
        let text_truncated = reached_cap || bytes.len() > MAX_ARCHIVE_TEXT_PREVIEW_BYTES;
        let has_utf16_bom =
            text_slice.starts_with(&[0xFF, 0xFE]) || text_slice.starts_with(&[0xFE, 0xFF]);
        if (has_utf16_bom || !text_slice.contains(&0))
            && let Some((decoded, encoding)) =
                vibex_fs::decode_text_bytes(text_slice, text_truncated, None)
        {
            return Ok(ArchiveEntryPreview {
                session_id: req.session_id,
                entry_path: entry_path.clone(),
                kind: ArchiveEntryPreviewKind::Text,
                size_bytes: actual_size,
                truncated: text_truncated,
                language: language_hint_for_path(&entry_path),
                encoding: Some(encoding),
                text_content: Some(decoded),
                image_mime: None,
                image_base64: None,
                hex_preview: None,
                detail: None,
            });
        }

        let hex_len = bytes.len().min(MAX_ARCHIVE_HEX_PREVIEW_BYTES);
        let hex_dump = format_hex_dump(&bytes[..hex_len]);
        Ok(ArchiveEntryPreview {
            session_id: req.session_id,
            entry_path,
            kind: ArchiveEntryPreviewKind::BinaryHex,
            size_bytes: actual_size,
            truncated: actual_size > hex_len as u64 || reached_cap,
            language: None,
            encoding: None,
            text_content: None,
            image_mime: None,
            image_base64: None,
            hex_preview: Some(hex_dump),
            detail: Some(format!("Binary payload ({actual_size} bytes)")),
        })
    }

    pub fn extract(&self, req: ExtractArchiveRequest) -> VibexResult<ExtractArchiveResult> {
        let (source_path, workspace_root, archive_rel_path, format, file_size_bytes) = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
                VibexError::conflict(
                    "archive_session_not_found",
                    format!("archive session {} was closed or evicted", req.session_id),
                )
            })?;
            session.last_accessed = Instant::now();
            let ws_root = session.workspace_root.clone().ok_or_else(|| {
                VibexError::permission(
                    "archive_extract_requires_workspace",
                    "extracting an external archive outside an active workspace is not permitted",
                )
            })?;
            (
                session.source_path.clone(),
                ws_root,
                session.snapshot.path.clone(),
                session.snapshot.format,
                session.snapshot.file_size_bytes,
            )
        };

        let canonical_root = std::fs::canonicalize(&workspace_root).map_err(|err| {
            VibexError::storage(
                "workspace_root_invalid",
                format!("failed to canonicalize workspace root: {err}"),
            )
        })?;

        let dest_rel = resolve_extract_destination_rel(
            &canonical_root,
            &archive_rel_path,
            req.target_subdir.as_deref(),
        )?;
        let dest_abs = canonical_root.join(&dest_rel);
        std::fs::create_dir_all(&dest_abs).map_err(|err| {
            VibexError::storage(
                "archive_extract_mkdir_failed",
                format!("failed to create extract destination directory: {err}"),
            )
        })?;
        let canonical_dest = std::fs::canonicalize(&dest_abs).map_err(|err| {
            VibexError::storage(
                "archive_extract_dest_invalid",
                format!("failed to verify extract destination: {err}"),
            )
        })?;
        if !canonical_dest.starts_with(&canonical_root) {
            return Err(VibexError::permission(
                "archive_extract_escape_blocked",
                "extract destination escapes workspace boundary",
            ));
        }

        let selected: Option<BTreeSet<String>> = if req.entry_paths.is_empty() {
            None
        } else {
            let mut set = BTreeSet::new();
            for raw in &req.entry_paths {
                let clean = sanitize_archive_entry_path(raw).ok_or_else(|| {
                    VibexError::validation(
                        "archive_entry_path_invalid",
                        format!("unsafe archive entry path `{raw}`"),
                    )
                })?;
                set.insert(clean);
            }
            Some(set)
        };

        let (extracted_files, extracted_bytes, skipped_entries) = extract_archive_bounded(
            &source_path,
            format,
            file_size_bytes,
            &canonical_dest,
            selected.as_ref(),
        )?;

        Ok(ExtractArchiveResult {
            destination_dir: dest_rel.replace('\\', "/"),
            extracted_files,
            extracted_bytes,
            skipped_entries,
        })
    }

    pub fn close_session(&self, session_id: &ArchiveSessionId) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sessions.remove(session_id);
    }

    pub async fn open_session_async(
        self: &Arc<Self>,
        req: OpenArchiveSessionRequest,
    ) -> VibexResult<ArchiveDocumentSnapshot> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.open_session(req))
            .await
            .map_err(|err| VibexError::process("archive_worker_join", err.to_string()))?
    }

    pub async fn read_entry_async(
        self: &Arc<Self>,
        req: ReadArchiveEntryRequest,
    ) -> VibexResult<ArchiveEntryPreview> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.read_entry(req))
            .await
            .map_err(|err| VibexError::process("archive_worker_join", err.to_string()))?
    }

    pub async fn extract_async(
        self: &Arc<Self>,
        req: ExtractArchiveRequest,
    ) -> VibexResult<ExtractArchiveResult> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.extract(req))
            .await
            .map_err(|err| VibexError::process("archive_worker_join", err.to_string()))?
    }

    pub async fn close_session_async(self: &Arc<Self>, session_id: ArchiveSessionId) {
        let this = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || this.close_session(&session_id)).await;
    }

    pub async fn dispatch_remote_action(
        self: &Arc<Self>,
        action: RemoteArchiveAction,
    ) -> VibexResult<serde_json::Value> {
        match action {
            RemoteArchiveAction::OpenSession(req) => {
                let snapshot = self.open_session_async(req).await?;
                serde_json::to_value(snapshot).map_err(|err| {
                    VibexError::process("archive_serialize_snapshot", err.to_string())
                })
            }
            RemoteArchiveAction::ReadEntry(req) => {
                let preview = self.read_entry_async(req).await?;
                serde_json::to_value(preview).map_err(|err| {
                    VibexError::process("archive_serialize_preview", err.to_string())
                })
            }
            RemoteArchiveAction::Extract(req) => {
                let result = self.extract_async(req).await?;
                serde_json::to_value(result).map_err(|err| {
                    VibexError::process("archive_serialize_extract", err.to_string())
                })
            }
            RemoteArchiveAction::CloseSession(req) => {
                self.close_session_async(req.session_id).await;
                Ok(serde_json::json!({ "closed": true }))
            }
        }
    }
}

fn check_compression_ratio(uncompressed: u64, compressed: u64) -> VibexResult<()> {
    if uncompressed <= ARCHIVE_RATIO_GRACE_BYTES {
        return Ok(());
    }
    let denom = compressed.max(1);
    if uncompressed / denom > MAX_ARCHIVE_COMPRESSION_RATIO {
        return Err(VibexError::validation(
            "archive_compression_ratio_exceeded",
            format!(
                "archive payload exceeds safe {MAX_ARCHIVE_COMPRESSION_RATIO}:1 decompression ratio limit"
            ),
        ));
    }
    Ok(())
}

fn detect_archive_format(path: &Path, display_path: &str) -> VibexResult<ArchiveFormat> {
    let mut header = [0u8; 8];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut header))
        .map_err(|err| {
            VibexError::storage(
                "archive_open_failed",
                format!("failed to open archive file: {err}"),
            )
        })?;
    let head = &header[..n];

    if let Some(hint) = ArchiveFormat::from_path(display_path) {
        // Verify magic header matches expected container family to prevent spoofed binaries.
        match hint {
            ArchiveFormat::Zip => {
                if head.len() >= 2 && &head[..2] == b"PK" {
                    return Ok(ArchiveFormat::Zip);
                }
                return Err(VibexError::validation(
                    "archive_magic_mismatch",
                    "file does not start with a valid ZIP header (PK)",
                ));
            }
            ArchiveFormat::TarGz | ArchiveFormat::Gzip => {
                if head.len() >= 2 && head[0] == 0x1F && head[1] == 0x8B {
                    return Ok(hint);
                }
                return Err(VibexError::validation(
                    "archive_magic_mismatch",
                    "file does not start with a valid GZIP header",
                ));
            }
            ArchiveFormat::TarBz2 | ArchiveFormat::Bzip2 => {
                if head.len() >= 3 && &head[..3] == b"BZh" {
                    return Ok(hint);
                }
                return Err(VibexError::validation(
                    "archive_magic_mismatch",
                    "file does not start with a valid BZIP2 header",
                ));
            }
            ArchiveFormat::TarZst | ArchiveFormat::Zstd => {
                if head.len() >= 4 && head[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
                    return Ok(hint);
                }
                return Err(VibexError::validation(
                    "archive_magic_mismatch",
                    "file does not start with a valid ZSTD header",
                ));
            }
            ArchiveFormat::TarXz | ArchiveFormat::Xz => {
                if head.len() >= 6 && head[..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
                    return Ok(hint);
                }
                return Err(VibexError::validation(
                    "archive_magic_mismatch",
                    "file does not start with a valid XZ header",
                ));
            }
            ArchiveFormat::SevenZ => {
                if head.len() >= 6 && head[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
                    return Ok(ArchiveFormat::SevenZ);
                }
                return Err(VibexError::validation(
                    "archive_magic_mismatch",
                    "file does not start with a valid 7z header",
                ));
            }
            ArchiveFormat::Tar => return Ok(ArchiveFormat::Tar),
        }
    }

    // Fallback magic sniffing when extension is absent/generic.
    if head.len() >= 2 && &head[..2] == b"PK" {
        return Ok(ArchiveFormat::Zip);
    }
    if head.len() >= 6 && head[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        return Ok(ArchiveFormat::SevenZ);
    }
    if head.len() >= 6 && head[..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
        return Ok(ArchiveFormat::Xz);
    }
    if head.len() >= 2 && head[0] == 0x1F && head[1] == 0x8B {
        return Ok(ArchiveFormat::Gzip);
    }
    if head.len() >= 3 && &head[..3] == b"BZh" {
        return Ok(ArchiveFormat::Bzip2);
    }
    if head.len() >= 4 && head[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return Ok(ArchiveFormat::Zstd);
    }

    Err(VibexError::validation(
        "archive_format_unsupported",
        "unsupported or unrecognized archive format",
    ))
}

fn split_entry_name_and_parent(normalized: &str) -> (String, String) {
    match normalized.rsplit_once('/') {
        Some((parent, name)) => (name.to_string(), parent.to_string()),
        None => (normalized.to_string(), String::new()),
    }
}

fn strip_single_stream_name(path: &Path, suffix: &str) -> String {
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("payload");
    let lower = fname.to_ascii_lowercase();
    if lower.ends_with(suffix) && fname.len() > suffix.len() {
        let candidate = &fname[..fname.len() - suffix.len()];
        if let Some(clean) = sanitize_archive_entry_path(candidate) {
            return clean;
        }
    }
    "payload".to_string()
}

type IndexResult = (
    Vec<ArchiveEntryMeta>,
    usize,
    bool,
    u64,
    BTreeMap<String, usize>,
);

fn index_archive(
    path: &Path,
    format: ArchiveFormat,
    file_size_bytes: u64,
) -> VibexResult<IndexResult> {
    match format {
        ArchiveFormat::Zip => index_zip(path, file_size_bytes),
        ArchiveFormat::Tar => {
            let file = File::open(path).map_err(io_err("archive_open_failed"))?;
            index_tar_reader(BufReader::new(file), file_size_bytes)
        }
        ArchiveFormat::TarGz => {
            let file = File::open(path).map_err(io_err("archive_open_failed"))?;
            index_tar_reader(GzDecoder::new(BufReader::new(file)), file_size_bytes)
        }
        ArchiveFormat::TarBz2 => {
            let file = File::open(path).map_err(io_err("archive_open_failed"))?;
            index_tar_reader(BzDecoder::new(BufReader::new(file)), file_size_bytes)
        }
        ArchiveFormat::TarZst => {
            let file = File::open(path).map_err(io_err("archive_open_failed"))?;
            let decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
                .map_err(io_err("archive_zstd_init_failed"))?;
            index_tar_reader(decoder, file_size_bytes)
        }
        ArchiveFormat::TarXz => {
            let file = File::open(path).map_err(io_err("archive_open_failed"))?;
            let decoder =
                XzReader::new_mem_limit(BufReader::new(file), true, XZ_DECODER_MEM_LIMIT_KB);
            index_tar_reader(decoder, file_size_bytes)
        }
        ArchiveFormat::SevenZ => index_sevenz(path, file_size_bytes),
        ArchiveFormat::Gzip | ArchiveFormat::Bzip2 | ArchiveFormat::Xz | ArchiveFormat::Zstd => {
            let suffix = match format {
                ArchiveFormat::Gzip => ".gz",
                ArchiveFormat::Bzip2 => ".bz2",
                ArchiveFormat::Xz => ".xz",
                ArchiveFormat::Zstd => ".zst",
                _ => "",
            };
            let inner = strip_single_stream_name(path, suffix);
            let (name, parent_dir) = split_entry_name_and_parent(&inner);
            let entry = ArchiveEntryMeta {
                path: inner,
                name,
                parent_dir,
                kind: ArchiveEntryKind::File,
                compressed_size: file_size_bytes,
                uncompressed_size: 0,
                modified_at_ms: None,
                is_encrypted: false,
                compression_method: Some(format.label().to_string()),
            };
            Ok((vec![entry], 1, false, 0, BTreeMap::new()))
        }
    }
}

fn index_zip(path: &Path, file_size_bytes: u64) -> VibexResult<IndexResult> {
    let file = File::open(path).map_err(io_err("archive_open_failed"))?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|err| {
        VibexError::validation(
            "archive_zip_invalid",
            format!("failed to parse ZIP central directory: {err}"),
        )
    })?;

    let total_raw = archive.len();
    let truncated_entries = total_raw > MAX_ARCHIVE_ENTRIES;
    let limit = total_raw.min(MAX_ARCHIVE_ENTRIES);

    let mut entries = Vec::with_capacity(limit);
    let mut zip_index_map = BTreeMap::new();
    let mut total_uncompressed: u64 = 0;

    for idx in 0..limit {
        let entry = archive.by_index_raw(idx).map_err(|err| {
            VibexError::validation(
                "archive_zip_entry_invalid",
                format!("failed to inspect ZIP entry #{idx}: {err}"),
            )
        })?;
        let Ok(raw_name) = entry.name() else {
            continue;
        };
        let Some(clean_path) = sanitize_archive_entry_path(raw_name.as_ref()) else {
            continue;
        };
        let is_dir = raw_name.ends_with('/') || entry.is_dir();
        let is_symlink = entry
            .unix_mode()
            .is_some_and(|m| (m & 0o170000) == 0o120000);
        let kind = if is_dir {
            ArchiveEntryKind::Directory
        } else if is_symlink {
            ArchiveEntryKind::Symlink
        } else {
            ArchiveEntryKind::File
        };
        let uncompressed_size = entry.size();
        let compressed_size = entry.compressed_size();
        if kind == ArchiveEntryKind::File {
            check_compression_ratio(uncompressed_size, compressed_size.max(1))?;
            total_uncompressed = total_uncompressed.saturating_add(uncompressed_size);
        }
        let (name, parent_dir) = split_entry_name_and_parent(&clean_path);
        zip_index_map.insert(clean_path.clone(), idx);
        entries.push(ArchiveEntryMeta {
            path: clean_path,
            name,
            parent_dir,
            kind,
            compressed_size,
            uncompressed_size,
            modified_at_ms: None,
            is_encrypted: entry.encrypted(),
            compression_method: Some(format!("{:?}", entry.compression())),
        });
    }

    check_compression_ratio(total_uncompressed, file_size_bytes)?;
    sort_archive_entries(&mut entries);
    Ok((
        entries,
        total_raw,
        truncated_entries,
        total_uncompressed,
        zip_index_map,
    ))
}

fn index_tar_reader<R: Read>(reader: R, file_size_bytes: u64) -> VibexResult<IndexResult> {
    let max_stream_bytes = file_size_bytes
        .saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO)
        .max(ARCHIVE_RATIO_GRACE_BYTES)
        .min(MAX_ARCHIVE_EXTRACT_TOTAL_BYTES.saturating_mul(2));
    let mut tar = tar::Archive::new(reader.take(max_stream_bytes));
    let raw_entries = tar.entries().map_err(|err| {
        VibexError::validation(
            "archive_tar_invalid",
            format!("failed to read TAR headers: {err}"),
        )
    })?;

    let mut entries = Vec::new();
    let mut total_entries = 0usize;
    let mut truncated_entries = false;
    let mut total_uncompressed = 0u64;

    for entry_res in raw_entries {
        let entry = entry_res.map_err(|err| {
            VibexError::validation(
                "archive_tar_entry_invalid",
                format!("corrupt or truncated TAR entry: {err}"),
            )
        })?;
        total_entries += 1;
        if entries.len() >= MAX_ARCHIVE_ENTRIES {
            truncated_entries = true;
            break;
        }
        let path_cow = entry.path().map_err(|err| {
            VibexError::validation(
                "archive_tar_path_invalid",
                format!("invalid TAR entry path: {err}"),
            )
        })?;
        let Some(clean_path) = sanitize_archive_entry_path(&path_cow.to_string_lossy()) else {
            continue;
        };
        let entry_type = entry.header().entry_type();
        let kind = if entry_type.is_dir() {
            ArchiveEntryKind::Directory
        } else if entry_type.is_symlink() || entry_type.is_hard_link() {
            ArchiveEntryKind::Symlink
        } else if entry_type.is_file() {
            ArchiveEntryKind::File
        } else {
            continue;
        };
        let size = entry.header().size().unwrap_or(0);
        if kind == ArchiveEntryKind::File {
            total_uncompressed = total_uncompressed.saturating_add(size);
            check_compression_ratio(total_uncompressed, file_size_bytes)?;
        }
        let mtime = entry
            .header()
            .mtime()
            .ok()
            .and_then(|s| i64::try_from(s).ok())
            .map(|s| s.saturating_mul(1000));
        let (name, parent_dir) = split_entry_name_and_parent(&clean_path);
        entries.push(ArchiveEntryMeta {
            path: clean_path,
            name,
            parent_dir,
            kind,
            compressed_size: 0,
            uncompressed_size: size,
            modified_at_ms: mtime,
            is_encrypted: false,
            compression_method: None,
        });
    }

    sort_archive_entries(&mut entries);
    Ok((
        entries,
        total_entries,
        truncated_entries,
        total_uncompressed,
        BTreeMap::new(),
    ))
}

fn sort_archive_entries(entries: &mut [ArchiveEntryMeta]) {
    entries.sort_by(|a, b| {
        let dir_ord = matches!(b.kind, ArchiveEntryKind::Directory)
            .cmp(&matches!(a.kind, ArchiveEntryKind::Directory));
        a.parent_dir
            .cmp(&b.parent_dir)
            .then(dir_ord)
            .then(
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase()),
            )
            .then(a.path.cmp(&b.path))
    });
}

fn read_bounded_from_reader<R: Read>(mut reader: R, limit: usize) -> VibexResult<(Vec<u8>, bool)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let target = limit.saturating_add(1);
    while buf.len() < target {
        let remaining = target - buf.len();
        let to_read = remaining.min(chunk.len());
        let n = reader
            .read(&mut chunk[..to_read])
            .map_err(io_err("archive_read_entry_failed"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let reached_cap = buf.len() > limit;
    if reached_cap {
        buf.truncate(limit);
    }
    Ok((buf, reached_cap))
}

fn read_entry_bytes_bounded(
    source_path: &Path,
    format: ArchiveFormat,
    file_size_bytes: u64,
    entry_path: &str,
    zip_index: Option<usize>,
    limit: usize,
) -> VibexResult<(Vec<u8>, bool)> {
    match format {
        ArchiveFormat::Zip => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let mut archive = ZipArchive::new(BufReader::new(file))
                .map_err(|err| VibexError::validation("archive_zip_invalid", err.to_string()))?;
            let idx = zip_index.ok_or_else(|| {
                VibexError::storage(
                    "archive_entry_not_found",
                    format!("ZIP index missing for `{entry_path}`"),
                )
            })?;
            let entry = archive.by_index(idx).map_err(|err| {
                VibexError::validation(
                    "archive_zip_read_failed",
                    format!("failed to decompress ZIP entry `{entry_path}`: {err}"),
                )
            })?;
            let compressed = entry.compressed_size().max(1);
            let (bytes, reached_cap) = read_bounded_from_reader(entry, limit)?;
            check_compression_ratio(bytes.len() as u64, compressed)?;
            Ok((bytes, reached_cap))
        }
        ArchiveFormat::Tar => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            read_tar_entry_bounded(BufReader::new(file), file_size_bytes, entry_path, limit)
        }
        ArchiveFormat::TarGz => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            read_tar_entry_bounded(
                GzDecoder::new(BufReader::new(file)),
                file_size_bytes,
                entry_path,
                limit,
            )
        }
        ArchiveFormat::TarBz2 => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            read_tar_entry_bounded(
                BzDecoder::new(BufReader::new(file)),
                file_size_bytes,
                entry_path,
                limit,
            )
        }
        ArchiveFormat::TarZst => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
                .map_err(io_err("archive_zstd_init_failed"))?;
            read_tar_entry_bounded(decoder, file_size_bytes, entry_path, limit)
        }
        ArchiveFormat::TarXz => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let decoder =
                XzReader::new_mem_limit(BufReader::new(file), true, XZ_DECODER_MEM_LIMIT_KB);
            read_tar_entry_bounded(decoder, file_size_bytes, entry_path, limit)
        }
        ArchiveFormat::SevenZ => {
            read_sevenz_entry_bounded(source_path, file_size_bytes, entry_path, limit)
        }
        ArchiveFormat::Gzip => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let (bytes, reached_cap) =
                read_bounded_from_reader(GzDecoder::new(BufReader::new(file)), limit)?;
            check_compression_ratio(bytes.len() as u64, file_size_bytes)?;
            Ok((bytes, reached_cap))
        }
        ArchiveFormat::Bzip2 => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let (bytes, reached_cap) =
                read_bounded_from_reader(BzDecoder::new(BufReader::new(file)), limit)?;
            check_compression_ratio(bytes.len() as u64, file_size_bytes)?;
            Ok((bytes, reached_cap))
        }
        ArchiveFormat::Xz => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let decoder =
                XzReader::new_mem_limit(BufReader::new(file), true, XZ_DECODER_MEM_LIMIT_KB);
            let (bytes, reached_cap) = read_bounded_from_reader(decoder, limit)?;
            check_compression_ratio(bytes.len() as u64, file_size_bytes)?;
            Ok((bytes, reached_cap))
        }
        ArchiveFormat::Zstd => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
                .map_err(io_err("archive_zstd_init_failed"))?;
            let (bytes, reached_cap) = read_bounded_from_reader(decoder, limit)?;
            check_compression_ratio(bytes.len() as u64, file_size_bytes)?;
            Ok((bytes, reached_cap))
        }
    }
}

fn read_tar_entry_bounded<R: Read>(
    reader: R,
    file_size_bytes: u64,
    target_path: &str,
    limit: usize,
) -> VibexResult<(Vec<u8>, bool)> {
    let max_stream_bytes = file_size_bytes
        .saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO)
        .max(ARCHIVE_RATIO_GRACE_BYTES)
        .min(MAX_ARCHIVE_EXTRACT_TOTAL_BYTES.saturating_mul(2));
    let mut tar = tar::Archive::new(reader.take(max_stream_bytes));
    let entries = tar
        .entries()
        .map_err(|err| VibexError::validation("archive_tar_invalid", err.to_string()))?;
    for entry_res in entries {
        let entry = entry_res
            .map_err(|err| VibexError::validation("archive_tar_entry_invalid", err.to_string()))?;
        let Ok(raw_path) = entry.path() else {
            continue;
        };
        if sanitize_archive_entry_path(&raw_path.to_string_lossy()).as_deref() == Some(target_path)
        {
            let (bytes, reached_cap) = read_bounded_from_reader(entry, limit)?;
            check_compression_ratio(bytes.len() as u64, file_size_bytes)?;
            return Ok((bytes, reached_cap));
        }
    }
    Err(VibexError::storage(
        "archive_entry_not_found",
        format!("entry `{target_path}` was not found in TAR archive"),
    ))
}

fn resolve_extract_destination_rel(
    canonical_root: &Path,
    archive_rel_path: &str,
    requested_subdir: Option<&str>,
) -> VibexResult<String> {
    if let Some(raw) = requested_subdir.filter(|s| !s.trim().is_empty()) {
        let clean = sanitize_archive_entry_path(raw).ok_or_else(|| {
            VibexError::validation(
                "archive_extract_target_invalid",
                "extract destination path is invalid or escapes workspace",
            )
        })?;
        return Ok(clean);
    }

    let normalized = archive_rel_path.replace('\\', "/");
    let (parent, filename) = match normalized.rsplit_once('/') {
        Some((p, n)) => (p, n),
        None => ("", normalized.as_str()),
    };
    let stem = strip_archive_stem(filename);
    let base = if parent.is_empty() {
        stem
    } else {
        format!("{parent}/{stem}")
    };
    if !canonical_root.join(&base).exists() {
        return Ok(base);
    }
    for n in 1..=99 {
        let candidate = if n == 1 {
            format!("{base}-extracted")
        } else {
            format!("{base}-extracted-{n}")
        };
        if !canonical_root.join(&candidate).exists() {
            return Ok(candidate);
        }
    }
    Err(VibexError::conflict(
        "archive_extract_target_exists",
        "could not allocate a free extraction folder name",
    ))
}

fn strip_archive_stem(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    for compound in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(compound) && filename.len() > compound.len() {
            return filename[..filename.len() - compound.len()].to_string();
        }
    }
    Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("extracted")
        .to_string()
}

fn copy_bounded_to_file<R: Read>(
    reader: &mut R,
    dest_file: &Path,
    canonical_dest_root: &Path,
    extracted_total: &mut u64,
    archive_file_size: u64,
) -> VibexResult<u64> {
    if let Some(parent) = dest_file.parent() {
        std::fs::create_dir_all(parent).map_err(io_err("archive_extract_mkdir_failed"))?;
        let canonical_parent =
            std::fs::canonicalize(parent).map_err(io_err("archive_extract_dest_invalid"))?;
        if !canonical_parent.starts_with(canonical_dest_root) {
            return Err(VibexError::permission(
                "archive_extract_escape_blocked",
                "extracted file parent escapes destination boundary",
            ));
        }
    }
    let mut out = File::create(dest_file).map_err(io_err("archive_extract_write_failed"))?;
    let mut buf = [0u8; 32 * 1024];
    let mut written = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(io_err("archive_extract_read_failed"))?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        *extracted_total = extracted_total.saturating_add(n as u64);
        if *extracted_total > MAX_ARCHIVE_EXTRACT_TOTAL_BYTES {
            let _ = std::fs::remove_file(dest_file);
            return Err(VibexError::validation(
                "archive_extract_limit_exceeded",
                format!(
                    "extracted bytes exceed {} MiB safety cap",
                    MAX_ARCHIVE_EXTRACT_TOTAL_BYTES / (1024 * 1024)
                ),
            ));
        }
        check_compression_ratio(*extracted_total, archive_file_size)?;
        out.write_all(&buf[..n])
            .map_err(io_err("archive_extract_write_failed"))?;
    }
    out.flush()
        .map_err(io_err("archive_extract_write_failed"))?;
    Ok(written)
}

fn extract_archive_bounded(
    source_path: &Path,
    format: ArchiveFormat,
    file_size_bytes: u64,
    canonical_dest: &Path,
    selected: Option<&BTreeSet<String>>,
) -> VibexResult<(usize, u64, usize)> {
    match format {
        ArchiveFormat::Zip => {
            extract_zip_bounded(source_path, file_size_bytes, canonical_dest, selected)
        }
        ArchiveFormat::Tar => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            extract_tar_bounded(
                BufReader::new(file),
                file_size_bytes,
                canonical_dest,
                selected,
            )
        }
        ArchiveFormat::TarGz => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            extract_tar_bounded(
                GzDecoder::new(BufReader::new(file)),
                file_size_bytes,
                canonical_dest,
                selected,
            )
        }
        ArchiveFormat::TarBz2 => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            extract_tar_bounded(
                BzDecoder::new(BufReader::new(file)),
                file_size_bytes,
                canonical_dest,
                selected,
            )
        }
        ArchiveFormat::TarZst => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
                .map_err(io_err("archive_zstd_init_failed"))?;
            extract_tar_bounded(decoder, file_size_bytes, canonical_dest, selected)
        }
        ArchiveFormat::TarXz => {
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let decoder =
                XzReader::new_mem_limit(BufReader::new(file), true, XZ_DECODER_MEM_LIMIT_KB);
            extract_tar_bounded(decoder, file_size_bytes, canonical_dest, selected)
        }
        ArchiveFormat::SevenZ => {
            extract_sevenz_bounded(source_path, file_size_bytes, canonical_dest, selected)
        }
        ArchiveFormat::Gzip | ArchiveFormat::Bzip2 | ArchiveFormat::Xz | ArchiveFormat::Zstd => {
            let suffix = match format {
                ArchiveFormat::Gzip => ".gz",
                ArchiveFormat::Bzip2 => ".bz2",
                ArchiveFormat::Xz => ".xz",
                ArchiveFormat::Zstd => ".zst",
                _ => "",
            };
            let inner = strip_single_stream_name(source_path, suffix);
            if let Some(filter) = selected
                && !filter.contains(&inner)
            {
                return Ok((0, 0, 0));
            }
            let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
            let dest_file = canonical_dest.join(&inner);
            let mut total = 0u64;
            match format {
                ArchiveFormat::Gzip => {
                    let mut dec = GzDecoder::new(BufReader::new(file));
                    copy_bounded_to_file(
                        &mut dec,
                        &dest_file,
                        canonical_dest,
                        &mut total,
                        file_size_bytes,
                    )?;
                }
                ArchiveFormat::Bzip2 => {
                    let mut dec = BzDecoder::new(BufReader::new(file));
                    copy_bounded_to_file(
                        &mut dec,
                        &dest_file,
                        canonical_dest,
                        &mut total,
                        file_size_bytes,
                    )?;
                }
                ArchiveFormat::Xz => {
                    let mut dec = XzReader::new_mem_limit(
                        BufReader::new(file),
                        true,
                        XZ_DECODER_MEM_LIMIT_KB,
                    );
                    copy_bounded_to_file(
                        &mut dec,
                        &dest_file,
                        canonical_dest,
                        &mut total,
                        file_size_bytes,
                    )?;
                }
                ArchiveFormat::Zstd => {
                    let mut dec = zstd::stream::read::Decoder::new(BufReader::new(file))
                        .map_err(io_err("archive_zstd_init_failed"))?;
                    copy_bounded_to_file(
                        &mut dec,
                        &dest_file,
                        canonical_dest,
                        &mut total,
                        file_size_bytes,
                    )?;
                }
                _ => {}
            }
            Ok((1, total, 0))
        }
    }
}

fn extract_zip_bounded(
    source_path: &Path,
    file_size_bytes: u64,
    canonical_dest: &Path,
    selected: Option<&BTreeSet<String>>,
) -> VibexResult<(usize, u64, usize)> {
    let file = File::open(source_path).map_err(io_err("archive_open_failed"))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|err| VibexError::validation("archive_zip_invalid", err.to_string()))?;
    let limit = archive.len().min(MAX_ARCHIVE_ENTRIES);

    let mut extracted_files = 0usize;
    let mut extracted_bytes = 0u64;
    let mut skipped_entries = 0usize;

    for idx in 0..limit {
        let mut entry = match archive.by_index(idx) {
            Ok(e) => e,
            Err(_) => {
                skipped_entries += 1;
                continue;
            }
        };
        let Ok(raw_name_cow) = entry.name() else {
            skipped_entries += 1;
            continue;
        };
        let raw_name = raw_name_cow.into_owned();
        let Some(clean_path) = sanitize_archive_entry_path(&raw_name) else {
            skipped_entries += 1;
            continue;
        };
        let is_symlink = entry
            .unix_mode()
            .is_some_and(|m| (m & 0o170000) == 0o120000);
        if is_symlink || entry.encrypted() {
            skipped_entries += 1;
            continue;
        }
        if let Some(filter) = selected
            && !filter.contains(&clean_path)
        {
            continue;
        }
        if raw_name.ends_with('/') || entry.is_dir() {
            let dir_path = canonical_dest.join(&clean_path);
            std::fs::create_dir_all(&dir_path).map_err(io_err("archive_extract_mkdir_failed"))?;
            continue;
        }
        let dest_file = canonical_dest.join(&clean_path);
        copy_bounded_to_file(
            &mut entry,
            &dest_file,
            canonical_dest,
            &mut extracted_bytes,
            file_size_bytes,
        )?;
        extracted_files += 1;
    }
    Ok((extracted_files, extracted_bytes, skipped_entries))
}

fn extract_tar_bounded<R: Read>(
    reader: R,
    file_size_bytes: u64,
    canonical_dest: &Path,
    selected: Option<&BTreeSet<String>>,
) -> VibexResult<(usize, u64, usize)> {
    let max_stream_bytes = file_size_bytes
        .saturating_mul(MAX_ARCHIVE_COMPRESSION_RATIO)
        .max(ARCHIVE_RATIO_GRACE_BYTES)
        .min(MAX_ARCHIVE_EXTRACT_TOTAL_BYTES.saturating_mul(2));
    let mut tar = tar::Archive::new(reader.take(max_stream_bytes));
    let entries = tar
        .entries()
        .map_err(|err| VibexError::validation("archive_tar_invalid", err.to_string()))?;

    let mut extracted_files = 0usize;
    let mut extracted_bytes = 0u64;
    let mut skipped_entries = 0usize;

    for (seen, entry_res) in entries.enumerate() {
        if seen >= MAX_ARCHIVE_ENTRIES {
            break;
        }
        let mut entry = entry_res
            .map_err(|err| VibexError::validation("archive_tar_entry_invalid", err.to_string()))?;
        let Ok(raw_path) = entry.path() else {
            skipped_entries += 1;
            continue;
        };
        let Some(clean_path) = sanitize_archive_entry_path(&raw_path.to_string_lossy()) else {
            skipped_entries += 1;
            continue;
        };
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            skipped_entries += 1;
            continue;
        }
        if let Some(filter) = selected
            && !filter.contains(&clean_path)
        {
            continue;
        }
        if kind.is_dir() {
            let dir_path = canonical_dest.join(&clean_path);
            std::fs::create_dir_all(&dir_path).map_err(io_err("archive_extract_mkdir_failed"))?;
            continue;
        }
        if !kind.is_file() {
            skipped_entries += 1;
            continue;
        }
        let dest_file = canonical_dest.join(&clean_path);
        copy_bounded_to_file(
            &mut entry,
            &dest_file,
            canonical_dest,
            &mut extracted_bytes,
            file_size_bytes,
        )?;
        extracted_files += 1;
    }
    Ok((extracted_files, extracted_bytes, skipped_entries))
}

fn index_sevenz(path: &Path, file_size_bytes: u64) -> VibexResult<IndexResult> {
    let reader = SevenZReader::open(path, SevenZPassword::empty()).map_err(|err| {
        let msg = err.to_string();
        if msg.to_ascii_lowercase().contains("password")
            || msg.to_ascii_lowercase().contains("encrypt")
        {
            VibexError::validation(
                "archive_7z_encrypted",
                "Password-protected 7z archives cannot be inspected without a password",
            )
        } else {
            VibexError::validation(
                "archive_7z_invalid",
                format!("failed to parse 7z header: {err}"),
            )
        }
    })?;
    let files = &reader.archive().files;
    let total_raw = files.len();
    let truncated_entries = total_raw > MAX_ARCHIVE_ENTRIES;
    let mut entries = Vec::with_capacity(total_raw.min(MAX_ARCHIVE_ENTRIES));
    let mut total_uncompressed = 0u64;

    for raw in files.iter().take(MAX_ARCHIVE_ENTRIES) {
        if raw.is_anti_item {
            continue;
        }
        let Some(clean_path) = sanitize_archive_entry_path(&raw.name) else {
            continue;
        };
        let kind = if raw.is_directory {
            ArchiveEntryKind::Directory
        } else {
            ArchiveEntryKind::File
        };
        if kind == ArchiveEntryKind::File {
            total_uncompressed = total_uncompressed.saturating_add(raw.size);
            check_compression_ratio(total_uncompressed, file_size_bytes)?;
        }
        let (name, parent_dir) = split_entry_name_and_parent(&clean_path);
        entries.push(ArchiveEntryMeta {
            path: clean_path,
            name,
            parent_dir,
            kind,
            compressed_size: raw.compressed_size,
            uncompressed_size: raw.size,
            modified_at_ms: None,
            is_encrypted: false,
            compression_method: Some("7z".to_string()),
        });
    }

    sort_archive_entries(&mut entries);
    Ok((
        entries,
        total_raw,
        truncated_entries,
        total_uncompressed,
        BTreeMap::new(),
    ))
}

fn read_sevenz_entry_bounded(
    source_path: &Path,
    file_size_bytes: u64,
    target_path: &str,
    limit: usize,
) -> VibexResult<(Vec<u8>, bool)> {
    let mut reader = SevenZReader::open(source_path, SevenZPassword::empty())
        .map_err(|err| VibexError::validation("archive_7z_invalid", err.to_string()))?;
    let mut found: Option<VibexResult<(Vec<u8>, bool)>> = None;
    let _ = reader.for_each_entries(|entry, data| {
        if entry.is_directory || entry.is_anti_item {
            return Ok(true);
        }
        if sanitize_archive_entry_path(&entry.name).as_deref() == Some(target_path) {
            let res = read_bounded_from_reader(data, limit).and_then(|(bytes, cap)| {
                check_compression_ratio(bytes.len() as u64, file_size_bytes)?;
                Ok((bytes, cap))
            });
            found = Some(res);
            return Ok(false);
        }
        Ok(true)
    });
    found.unwrap_or_else(|| {
        Err(VibexError::storage(
            "archive_entry_not_found",
            format!("entry `{target_path}` was not found in 7z archive"),
        ))
    })
}

fn extract_sevenz_bounded(
    source_path: &Path,
    file_size_bytes: u64,
    canonical_dest: &Path,
    selected: Option<&BTreeSet<String>>,
) -> VibexResult<(usize, u64, usize)> {
    let mut reader = SevenZReader::open(source_path, SevenZPassword::empty())
        .map_err(|err| VibexError::validation("archive_7z_invalid", err.to_string()))?;
    let mut extracted_files = 0usize;
    let mut extracted_bytes = 0u64;
    let mut skipped_entries = 0usize;
    let mut seen = 0usize;
    let mut extract_err: Option<VibexError> = None;

    let res = reader.for_each_entries(|entry, mut data| {
        if seen >= MAX_ARCHIVE_ENTRIES {
            return Ok(false);
        }
        seen += 1;
        if entry.is_anti_item {
            skipped_entries += 1;
            return Ok(true);
        }
        let Some(clean_path) = sanitize_archive_entry_path(&entry.name) else {
            skipped_entries += 1;
            return Ok(true);
        };
        if let Some(filter) = selected
            && !filter.contains(&clean_path)
        {
            return Ok(true);
        }
        if entry.is_directory {
            let dir_path = canonical_dest.join(&clean_path);
            if let Err(err) = std::fs::create_dir_all(&dir_path) {
                extract_err = Some(VibexError::storage(
                    "archive_extract_mkdir_failed",
                    err.to_string(),
                ));
                return Ok(false);
            }
            return Ok(true);
        }
        let dest_file = canonical_dest.join(&clean_path);
        match copy_bounded_to_file(
            &mut data,
            &dest_file,
            canonical_dest,
            &mut extracted_bytes,
            file_size_bytes,
        ) {
            Ok(_) => {
                extracted_files += 1;
                Ok(true)
            }
            Err(err) => {
                extract_err = Some(err);
                Ok(false)
            }
        }
    });

    if let Some(err) = extract_err {
        return Err(err);
    }
    res.map_err(|err| VibexError::validation("archive_7z_extract_failed", err.to_string()))?;
    Ok((extracted_files, extracted_bytes, skipped_entries))
}

fn image_mime_for_path(path: &str) -> Option<&'static str> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

fn language_hint_for_path(path: &str) -> Option<String> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    let lang = match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "xml" | "plist" | "manifest" => "xml",
        "md" | "markdown" => "markdown",
        "html" | "htm" => "html",
        "css" => "css",
        "sh" | "bash" | "zsh" => "bash",
        "sql" => "sql",
        "java" | "kt" => "java",
        "c" | "h" => "c",
        "cc" | "cpp" | "hpp" => "cpp",
        "go" => "go",
        "txt" | "log" | "cfg" | "ini" | "conf" => "plaintext",
        _ => return None,
    };
    Some(lang.to_string())
}

fn format_hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let offset = row * 16;
        out.push_str(&format!("{offset:08x}  "));
        for i in 0..16 {
            if let Some(b) = chunk.get(i) {
                out.push_str(&format!("{b:02x} "));
            } else {
                out.push_str("   ");
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &b in chunk {
            let ch = if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            };
            out.push(ch);
        }
        out.push_str("|\n");
    }
    out
}

fn io_err(code: &'static str) -> impl FnOnce(std::io::Error) -> VibexError {
    move |err| VibexError::storage(code, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tempfile::tempdir;
    use vibex_core::FileEncoding;
    use zip::write::SimpleFileOptions;

    fn make_service(root: PathBuf, ws_id: WorkspaceId) -> Arc<ArchiveService> {
        let resolver: WorkspaceRootResolver = Arc::new(move |id| {
            if id == &ws_id {
                Some(root.clone())
            } else {
                None
            }
        });
        Arc::new(ArchiveService::new(Some(resolver)))
    }

    #[test]
    fn zip_indexes_decodes_gb18030_blocks_traversal_and_extracts_safely() {
        let dir = tempdir().unwrap();
        let ws_id = WorkspaceId::new();
        let zip_path = dir.path().join("bundle.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();

            writer.start_file("pkg/README.md", opts).unwrap();
            writer.write_all(b"# Hello Archive\n").unwrap();

            // GB18030 encoded Chinese file inside ZIP
            let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("中文配置：成功");
            writer.start_file("pkg/config_gbk.txt", opts).unwrap();
            writer.write_all(&gbk_bytes).unwrap();

            // Malicious path traversal entry must be dropped from index and skipped on extract
            writer.start_file("../../escape.txt", opts).unwrap();
            writer.write_all(b"evil").unwrap();

            // Binary payload
            writer.start_file("bin/data.bin", opts).unwrap();
            writer
                .write_all(&[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00])
                .unwrap();

            writer.finish().unwrap();
        }

        let svc = make_service(dir.path().to_path_buf(), ws_id.clone());
        let snap = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id),
                path: "bundle.zip".to_string(),
            })
            .unwrap();
        assert_eq!(snap.format, ArchiveFormat::Zip);
        assert!(snap.can_extract_to_workspace);
        assert!(snap.entries.iter().any(|e| e.path == "pkg/README.md"));
        assert!(snap.entries.iter().any(|e| e.path == "pkg/config_gbk.txt"));
        assert!(!snap.entries.iter().any(|e| e.path.contains("escape")));

        let gbk_preview = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: snap.session_id.clone(),
                entry_path: "pkg/config_gbk.txt".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(gbk_preview.kind, ArchiveEntryPreviewKind::Text);
        assert_eq!(gbk_preview.encoding, Some(FileEncoding::Gb18030));
        assert_eq!(gbk_preview.text_content.as_deref(), Some("中文配置：成功"));

        let bin_preview = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: snap.session_id.clone(),
                entry_path: "bin/data.bin".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(bin_preview.kind, ArchiveEntryPreviewKind::BinaryHex);
        assert!(
            bin_preview
                .hex_preview
                .as_deref()
                .is_some_and(|h| h.contains("00 61 73 6d"))
        );

        let extracted = svc
            .extract(ExtractArchiveRequest {
                session_id: snap.session_id.clone(),
                target_subdir: None,
                entry_paths: Vec::new(),
            })
            .unwrap();
        assert_eq!(extracted.destination_dir, "bundle");
        assert_eq!(extracted.extracted_files, 3);
        assert_eq!(extracted.skipped_entries, 1);
        assert!(dir.path().join("bundle/pkg/README.md").exists());
        assert!(!dir.path().parent().unwrap().join("escape.txt").exists());
    }

    #[test]
    fn tar_gz_and_single_gz_inspect_and_extract() {
        let dir = tempdir().unwrap();
        let ws_id = WorkspaceId::new();

        // 1. tar.gz
        let tgz_path = dir.path().join("release.tar.gz");
        {
            let file = File::create(&tgz_path).unwrap();
            let enc = GzEncoder::new(file, Compression::default());
            let mut builder = tar::Builder::new(enc);
            let data = b"fn main() { println!(\"ok\"); }\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "src/main.rs", &data[..])
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }

        // 2. single-stream .log.gz
        let gz_path = dir.path().join("app.log.gz");
        {
            let file = File::create(&gz_path).unwrap();
            let mut enc = GzEncoder::new(file, Compression::default());
            enc.write_all(b"INFO booted cleanly\n").unwrap();
            enc.finish().unwrap();
        }

        let svc = make_service(dir.path().to_path_buf(), ws_id.clone());

        let tgz_snap = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id.clone()),
                path: "release.tar.gz".to_string(),
            })
            .unwrap();
        assert_eq!(tgz_snap.format, ArchiveFormat::TarGz);
        assert_eq!(tgz_snap.entries.len(), 1);
        assert_eq!(tgz_snap.entries[0].path, "src/main.rs");

        let main_preview = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: tgz_snap.session_id.clone(),
                entry_path: "src/main.rs".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(main_preview.language.as_deref(), Some("rust"));
        assert!(
            main_preview
                .text_content
                .as_deref()
                .unwrap()
                .contains("println!")
        );

        let gz_snap = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id),
                path: "app.log.gz".to_string(),
            })
            .unwrap();
        assert_eq!(gz_snap.format, ArchiveFormat::Gzip);
        assert_eq!(gz_snap.entries[0].path, "app.log");
        let log_preview = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: gz_snap.session_id.clone(),
                entry_path: "app.log".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(
            log_preview.text_content.as_deref(),
            Some("INFO booted cleanly\n")
        );
    }

    #[test]
    fn zip_bomb_ratio_is_rejected_before_allocation() {
        let dir = tempdir().unwrap();
        let ws_id = WorkspaceId::new();
        let bomb_path = dir.path().join("bomb.zip");
        {
            let file = File::create(&bomb_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("zeros.txt", opts).unwrap();
            // 4 MiB of zeros compresses to ~4 KiB (~1000:1 > 100:1 limit)
            let zeros = vec![0u8; 4 * 1024 * 1024];
            writer.write_all(&zeros).unwrap();
            writer.finish().unwrap();
        }
        let svc = make_service(dir.path().to_path_buf(), ws_id.clone());
        let err = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id),
                path: "bomb.zip".to_string(),
            })
            .unwrap_err();
        assert_eq!(err.code, "archive_compression_ratio_exceeded");
    }

    #[test]
    fn tar_xz_single_xz_and_7z_inspect_preview_and_extract() {
        let dir = tempdir().unwrap();
        let ws_id = WorkspaceId::new();

        // 1. .tar.xz
        let txz_path = dir.path().join("pkg.tar.xz");
        {
            let file = File::create(&txz_path).unwrap();
            let xz = lzma_rust2::XzWriter::new(file, lzma_rust2::XzOptions::default()).unwrap();
            let mut tar_builder = tar::Builder::new(xz);
            let body = b"name = \"vibex\"\n";
            let mut hdr = tar::Header::new_gnu();
            hdr.set_size(body.len() as u64);
            hdr.set_mode(0o644);
            hdr.set_cksum();
            tar_builder
                .append_data(&mut hdr, "Cargo.toml", &body[..])
                .unwrap();
            tar_builder.into_inner().unwrap().finish().unwrap();
        }

        // 2. single-stream .log.xz
        let xz_path = dir.path().join("trace.log.xz");
        {
            let file = File::create(&xz_path).unwrap();
            let mut xz = lzma_rust2::XzWriter::new(file, lzma_rust2::XzOptions::default()).unwrap();
            xz.write_all(b"TRACE xz ok\n").unwrap();
            xz.finish().unwrap();
        }

        // 3. .7z archive
        let sz_path = dir.path().join("kit.7z");
        {
            let file = File::create(&sz_path).unwrap();
            let mut writer = sevenz_rust2::ArchiveWriter::new(file).unwrap();
            let entry = sevenz_rust2::ArchiveEntry::new_file("docs/hello.md");
            writer
                .push_archive_entry(entry, Some(&b"# SevenZ Works\n"[..]))
                .unwrap();
            writer.finish().unwrap();
        }

        let svc = make_service(dir.path().to_path_buf(), ws_id.clone());

        let txz = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id.clone()),
                path: "pkg.tar.xz".to_string(),
            })
            .unwrap();
        assert_eq!(txz.format, ArchiveFormat::TarXz);
        assert_eq!(txz.entries[0].path, "Cargo.toml");
        let toml_prev = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: txz.session_id.clone(),
                entry_path: "Cargo.toml".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(
            toml_prev.text_content.as_deref(),
            Some("name = \"vibex\"\n")
        );

        let xz = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id.clone()),
                path: "trace.log.xz".to_string(),
            })
            .unwrap();
        assert_eq!(xz.format, ArchiveFormat::Xz);
        assert_eq!(xz.entries[0].path, "trace.log");
        let trace_prev = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: xz.session_id.clone(),
                entry_path: "trace.log".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(trace_prev.text_content.as_deref(), Some("TRACE xz ok\n"));

        let sz = svc
            .open_session(OpenArchiveSessionRequest {
                workspace_id: Some(ws_id),
                path: "kit.7z".to_string(),
            })
            .unwrap();
        assert_eq!(sz.format, ArchiveFormat::SevenZ);
        assert_eq!(sz.entries[0].path, "docs/hello.md");
        let md_prev = svc
            .read_entry(ReadArchiveEntryRequest {
                session_id: sz.session_id.clone(),
                entry_path: "docs/hello.md".to_string(),
                max_bytes: None,
            })
            .unwrap();
        assert_eq!(md_prev.text_content.as_deref(), Some("# SevenZ Works\n"));

        let extracted = svc
            .extract(ExtractArchiveRequest {
                session_id: sz.session_id,
                target_subdir: None,
                entry_paths: Vec::new(),
            })
            .unwrap();
        assert_eq!(extracted.destination_dir, "kit");
        assert_eq!(extracted.extracted_files, 1);
        assert!(dir.path().join("kit/docs/hello.md").exists());
    }
}
