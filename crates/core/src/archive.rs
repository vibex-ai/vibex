//! Authoritative read-only & bounded-extract archive workbench DTOs
//! (`.zip`, `.jar`, `.apk`, `.whl`, `.vbxpkg`, `.tar`, `.tgz`, `.tar.gz`,
//! `.gz`, `.tbz2`, `.tar.bz2`, `.bz2`, `.tzst`, `.tar.zst`, `.zst`)
//! shared between `crates/archive-viewer`, `DesktopRuntime`, Remote Protocol v2,
//! `vibex-backend`, `vibex-archive-ui`, Desktop, and Mobile clients.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{FileEncoding, RemoteAuthProof, WorkspaceId};

pub const MAX_ARCHIVE_SESSIONS: usize = 16;
pub const ARCHIVE_SESSION_IDLE_TIMEOUT_SECS: u64 = 300;
pub const MAX_ARCHIVE_SOURCE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_ARCHIVE_ENTRIES: usize = 10_000;
pub const MAX_ARCHIVE_COMPRESSION_RATIO: u64 = 100;
pub const ARCHIVE_RATIO_GRACE_BYTES: u64 = 1024 * 1024;
pub const MAX_ARCHIVE_ENTRY_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ARCHIVE_TEXT_PREVIEW_BYTES: usize = 256 * 1024;
pub const MAX_ARCHIVE_HEX_PREVIEW_BYTES: usize = 4 * 1024;
pub const MAX_ARCHIVE_EXTRACT_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArchiveSessionId(pub String);

impl ArchiveSessionId {
    pub fn new() -> Self {
        Self(format!("arc_{}", Uuid::new_v4().simple()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ArchiveSessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ArchiveSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    SevenZ,
}

impl ArchiveFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP",
            Self::Tar => "TAR",
            Self::TarGz => "TAR.GZ",
            Self::TarBz2 => "TAR.BZ2",
            Self::TarXz => "TAR.XZ",
            Self::TarZst => "TAR.ZST",
            Self::Gzip => "GZIP",
            Self::Bzip2 => "BZIP2",
            Self::Xz => "XZ",
            Self::Zstd => "ZSTD",
            Self::SevenZ => "7Z",
        }
    }

    pub fn from_path(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            return Some(Self::TarGz);
        }
        if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") || lower.ends_with(".tbz") {
            return Some(Self::TarBz2);
        }
        if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
            return Some(Self::TarXz);
        }
        if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
            return Some(Self::TarZst);
        }
        if lower.ends_with(".zip")
            || lower.ends_with(".jar")
            || lower.ends_with(".apk")
            || lower.ends_with(".whl")
            || lower.ends_with(".vbxpkg")
        {
            return Some(Self::Zip);
        }
        if lower.ends_with(".7z") {
            return Some(Self::SevenZ);
        }
        if lower.ends_with(".tar") {
            return Some(Self::Tar);
        }
        if lower.ends_with(".gz") {
            return Some(Self::Gzip);
        }
        if lower.ends_with(".bz2") {
            return Some(Self::Bzip2);
        }
        if lower.ends_with(".xz") {
            return Some(Self::Xz);
        }
        if lower.ends_with(".zst") {
            return Some(Self::Zstd);
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveEntryKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntryMeta {
    pub path: String,
    pub name: String,
    pub parent_dir: String,
    pub kind: ArchiveEntryKind,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at_ms: Option<i64>,
    #[serde(default)]
    pub is_encrypted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression_method: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveDocumentSnapshot {
    pub session_id: ArchiveSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
    pub title: String,
    pub format: ArchiveFormat,
    pub file_size_bytes: u64,
    pub total_entries: usize,
    #[serde(default)]
    pub truncated_entries: bool,
    pub total_uncompressed_bytes: u64,
    #[serde(default)]
    pub can_extract_to_workspace: bool,
    pub entries: Vec<ArchiveEntryMeta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveEntryPreviewKind {
    Text,
    Image,
    BinaryHex,
    Directory,
    Encrypted,
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntryPreview {
    pub session_id: ArchiveSessionId,
    pub entry_path: String,
    pub kind: ArchiveEntryPreviewKind,
    pub size_bytes: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<FileEncoding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hex_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenArchiveSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadArchiveEntryRequest {
    pub session_id: ArchiveSessionId,
    pub entry_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractArchiveRequest {
    pub session_id: ArchiveSessionId,
    /// Optional workspace-relative destination directory; when omitted, defaults
    /// to a conflict-free folder next to the archive inside the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_subdir: Option<String>,
    /// Optional subset of normalized inner entry paths to extract; empty extracts all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractArchiveResult {
    pub destination_dir: String,
    pub extracted_files: usize,
    pub extracted_bytes: u64,
    pub skipped_entries: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseArchiveSessionRequest {
    pub session_id: ArchiveSessionId,
}

/// Typed Remote Protocol v2 archive operations routed over `RemoteWorkbenchRequest::ArchiveRpc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "payload", rename_all = "snake_case")]
pub enum RemoteArchiveAction {
    OpenSession(OpenArchiveSessionRequest),
    ReadEntry(ReadArchiveEntryRequest),
    Extract(ExtractArchiveRequest),
    CloseSession(CloseArchiveSessionRequest),
}

impl RemoteArchiveAction {
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::OpenSession(_) | Self::ReadEntry(_) | Self::CloseSession(_)
        )
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::OpenSession(_) => "open_session",
            Self::ReadEntry(_) => "read_entry",
            Self::Extract(_) => "extract",
            Self::CloseSession(_) => "close_session",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteArchiveRpcRequest {
    pub auth: RemoteAuthProof,
    pub action: RemoteArchiveAction,
}

impl fmt::Debug for RemoteArchiveRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteArchiveRpcRequest")
            .field("auth", &"<redacted>")
            .field("action", &self.action.label())
            .finish()
    }
}

/// Sanitizes an untrusted archive entry path into a safe, normalized relative
/// `/`-separated path without leading slashes, drive prefixes, NUL bytes, or
/// `..` traversal segments. Returns `None` if the entry is unsafe or empty.
pub fn sanitize_archive_entry_path(raw: &str) -> Option<String> {
    if raw.contains('\0') {
        return None;
    }
    let replaced = raw.replace('\\', "/");
    let trimmed = replaced.trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains(':') {
            return None;
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Formats a unified Vibex AI context anchor for an archive or an entry inside it.
/// Example: `@dist/app.whl!/pkg/METADATA`.
pub fn format_archive_context_anchor(archive_path: &str, entry_path: Option<&str>) -> String {
    let clean_archive = archive_path.trim().trim_start_matches('@');
    match entry_path.and_then(sanitize_archive_entry_path) {
        Some(inner) => format!("@{clean_archive}!/{inner}"),
        None => format!("@{clean_archive}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_detection_distinguishes_compound_tar_and_single_streams() {
        assert_eq!(
            ArchiveFormat::from_path("dist/release.tar.gz"),
            Some(ArchiveFormat::TarGz)
        );
        assert_eq!(
            ArchiveFormat::from_path("dist/release.TGZ"),
            Some(ArchiveFormat::TarGz)
        );
        assert_eq!(
            ArchiveFormat::from_path("bundle.tar.bz2"),
            Some(ArchiveFormat::TarBz2)
        );
        assert_eq!(
            ArchiveFormat::from_path("bundle.tar.zst"),
            Some(ArchiveFormat::TarZst)
        );
        assert_eq!(
            ArchiveFormat::from_path("pkg/app.whl"),
            Some(ArchiveFormat::Zip)
        );
        assert_eq!(
            ArchiveFormat::from_path("plugin.vbxpkg"),
            Some(ArchiveFormat::Zip)
        );
        assert_eq!(
            ArchiveFormat::from_path("logs/app.log.gz"),
            Some(ArchiveFormat::Gzip)
        );
        assert_eq!(ArchiveFormat::from_path("notes.txt"), None);
    }

    #[test]
    fn sanitize_rejects_traversal_and_formats_anchors() {
        assert_eq!(sanitize_archive_entry_path("../../etc/passwd"), None);
        assert_eq!(sanitize_archive_entry_path("C:\\windows\\system32"), None);
        assert_eq!(sanitize_archive_entry_path("foo\0bar"), None);
        assert_eq!(
            sanitize_archive_entry_path("./pkg\\METADATA"),
            Some("pkg/METADATA".to_string())
        );
        assert_eq!(
            format_archive_context_anchor("dist/app.whl", Some("pkg/METADATA")),
            "@dist/app.whl!/pkg/METADATA"
        );
    }
}
