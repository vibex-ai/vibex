use serde::{Deserialize, Serialize};

use crate::ids::WorkspaceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileEntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilePreviewKind {
    Text,
    Markdown,
    Image,
    Binary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FileEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
    Big5,
    ShiftJis,
    EucKr,
    Windows1252,
    Latin1,
    Binary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FileLineEnding {
    #[default]
    None,
    Lf,
    Crlf,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTreeRequest {
    pub workspace_id: WorkspaceId,
    pub path: Option<String>,
    pub max_depth: Option<u32>,
    pub include_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTreeEntry {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub name: String,
    pub parent_path: Option<String>,
    pub kind: FileEntryKind,
    pub size_bytes: Option<u64>,
    pub modified_at_ms: Option<i64>,
    pub hidden: bool,
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReadRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub max_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding_override: Option<FileEncoding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReadResponse {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub name: String,
    pub preview_kind: FilePreviewKind,
    pub content: Option<String>,
    pub size_bytes: u64,
    pub modified_at_ms: Option<i64>,
    pub language: Option<String>,
    pub truncated: bool,
    #[serde(default)]
    pub encoding: FileEncoding,
    #[serde(default)]
    pub line_ending: FileLineEnding,
    #[serde(default)]
    pub content_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWriteRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub content: String,
    pub create_if_missing: bool,
    #[serde(default)]
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub encoding: Option<FileEncoding>,
    #[serde(default)]
    pub line_ending: Option<FileLineEnding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMutationRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub new_path: Option<String>,
    pub recursive: bool,
    pub overwrite: bool,
}

/// Maximum raw byte payload per chunked binary write RPC (fits inside Relay
/// E2EE envelopes after base64 + JSON framing).
pub const FILE_WRITE_BYTES_MAX_CHUNK_BYTES: usize = 512 * 1024;

/// Maximum total byte size accepted by workspace binary file writes (64 MiB).
pub const FILE_WRITE_BYTES_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// Bounded binary file write request (single-shot or chunked by `offset`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWriteBytesRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub bytes_base64: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default = "default_true")]
    pub truncate: bool,
    #[serde(default = "default_true")]
    pub create_if_missing: bool,
    #[serde(default = "default_true")]
    pub overwrite: bool,
}

impl std::fmt::Debug for FileWriteBytesRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FileWriteBytesRequest")
            .field("workspace_id", &self.workspace_id)
            .field("path", &self.path)
            .field("bytes_base64_len", &self.bytes_base64.len())
            .field("offset", &self.offset)
            .field("truncate", &self.truncate)
            .field("create_if_missing", &self.create_if_missing)
            .field("overwrite", &self.overwrite)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWriteBytesResponse {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub bytes_written: u64,
    pub total_size: u64,
}

/// Hard cap per Hex slice RPC (64 KiB).
pub const FILE_HEX_SLICE_MAX_BYTES: usize = 64 * 1024;
/// Default Hex inspector page size (4 KiB = 256 rows × 16 bytes).
pub const FILE_HEX_DEFAULT_PAGE_BYTES: usize = 4 * 1024;
/// Files above 8 MiB automatically switch from full-file editor to paged streaming log view.
pub const LARGE_TEXT_STREAM_THRESHOLD_BYTES: u64 = 8 * 1024 * 1024;
/// Hard cap on lines returned per Large Log stream window RPC.
pub const FILE_LINES_WINDOW_MAX_LINES: usize = 500;
/// Default window size for Large Log stream views.
pub const FILE_LINES_WINDOW_DEFAULT_LINES: usize = 200;
/// Maximum bytes decoded for a single streamed log line before truncation.
pub const FILE_LINES_MAX_LINE_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHexSliceRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub offset: u64,
    pub length: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHexSliceResponse {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub name: String,
    pub total_size: u64,
    pub offset: u64,
    pub bytes_base64: String,
    pub byte_len: usize,
    pub eof: bool,
    pub magic_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLinesWindowRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    /// 1-based start line (ignored when `from_tail` is true).
    #[serde(default = "default_one")]
    pub start_line: u64,
    #[serde(default = "default_lines_window")]
    pub line_count: usize,
    #[serde(default)]
    pub from_tail: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding_override: Option<FileEncoding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStreamLine {
    pub line_number: u64,
    pub byte_offset: u64,
    pub text: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLinesWindowResponse {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub name: String,
    pub file_size_bytes: u64,
    pub encoding: FileEncoding,
    pub start_line: u64,
    pub end_line: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_total_lines: Option<u64>,
    pub has_more: bool,
    #[serde(default)]
    pub from_tail: bool,
    #[serde(default)]
    pub filter_active: bool,
    pub lines: Vec<FileStreamLine>,
}

const fn default_one() -> u64 {
    1
}

const fn default_lines_window() -> usize {
    FILE_LINES_WINDOW_DEFAULT_LINES
}

/// Sniffs common binary magic headers for the HexBinary identity card & inspector.
pub fn sniff_binary_magic_label(head: &[u8]) -> &'static str {
    if head.len() >= 4 && &head[..4] == b"\x7FELF" {
        return match head.get(4) {
            Some(2) => "ELF 64-bit executable / shared object",
            Some(1) => "ELF 32-bit executable / shared object",
            _ => "ELF binary",
        };
    }
    if head.len() >= 4
        && matches!(
            &head[..4],
            [0xFE, 0xED, 0xFA, 0xCE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCE, 0xFA, 0xED, 0xFE]
                | [0xCF, 0xFA, 0xED, 0xFE]
                | [0xCA, 0xFE, 0xBA, 0xBE]
        )
    {
        if head[..4] == [0xCA, 0xFE, 0xBA, 0xBE]
            && head
                .get(4..8)
                .is_some_and(|b| b[0] == 0 && b[1] == 0 && u16::from_be_bytes([b[2], b[3]]) >= 45)
        {
            return "JVM Class bytecode";
        }
        return "Mach-O binary";
    }
    if head.len() >= 2 && &head[..2] == b"MZ" {
        return "Windows PE / DOS executable";
    }
    if head.len() >= 4 && &head[..4] == b"\0asm" {
        return "WebAssembly binary (WASM)";
    }
    if head.len() >= 16 && &head[..16] == b"SQLite format 3\0" {
        return "SQLite 3 database";
    }
    if head.len() >= 4 && &head[..4] == b"%PDF" {
        return "PDF document";
    }
    if head.len() >= 4 && &head[..4] == b"PAR1" {
        return "Apache Parquet columnar file";
    }
    if head.len() >= 6 && head[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        return "7z archive";
    }
    if head.len() >= 6 && head[..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
        return "XZ compressed stream";
    }
    if head.len() >= 4 && head[..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return "Zstandard compressed stream";
    }
    if head.len() >= 2 && head[0] == 0x1F && head[1] == 0x8B {
        return "GZIP compressed stream";
    }
    if head.len() >= 2 && &head[..2] == b"PK" {
        return "ZIP container";
    }
    if head.len() >= 8 && head[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return "PNG image";
    }
    if head.len() >= 3 && head[..3] == [0xFF, 0xD8, 0xFF] {
        return "JPEG image";
    }
    if head.len() >= 4 && &head[..4] == b"fLaC" {
        return "FLAC lossless audio";
    }
    if head.len() >= 4 && &head[..4] == b"OggS" {
        return "Ogg container";
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        return "WAV audio";
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return "ISO BMFF / MP4 container";
    }
    if head.is_empty() {
        return "Empty file";
    }
    "Binary data"
}

/// Formats a unified Vibex AI context anchor for a HexBinary slice (`@boot.wasm#0x000001A0+32`).
pub fn format_hex_context_anchor(path: &str, offset: u64, len: usize) -> String {
    let clean = path.trim().trim_start_matches('@');
    let len = len.max(1);
    format!("@{clean}#0x{offset:08X}+{len}")
}

/// Formats a unified Vibex AI context anchor for a streamed log range (`@logs/app.log:12040-12085`).
pub fn format_log_context_anchor(path: &str, start_line: u64, end_line: u64) -> String {
    let clean = path.trim().trim_start_matches('@');
    let s = start_line.max(1);
    let e = end_line.max(s);
    if s == e {
        format!("@{clean}:{s}")
    } else {
        format!("@{clean}:{s}-{e}")
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchRequest {
    pub workspace_id: WorkspaceId,
    pub query: String,
    pub include_content: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub include_ignored: bool,
    #[serde(default)]
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub include_globs: Vec<String>,
    #[serde(default)]
    pub exclude_globs: Vec<String>,
    #[serde(default)]
    pub fuzzy: bool,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResult {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub name: String,
    pub kind: FileEntryKind,
    pub line: Option<u32>,
    pub snippet: Option<String>,
    #[serde(default)]
    pub match_start: Option<u32>,
    #[serde(default)]
    pub match_end: Option<u32>,
    #[serde(default)]
    pub matched_text: Option<String>,
    #[serde(default)]
    pub snippet_match_start: Option<u32>,
    #[serde(default)]
    pub snippet_match_end: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_file_search_payloads_default_new_match_fields() {
        let request: FileSearchRequest = serde_json::from_value(serde_json::json!({
            "workspaceId": "workspace_legacy",
            "query": "needle",
            "includeContent": true,
            "limit": 20
        }))
        .unwrap();
        assert!(!request.case_sensitive);
        assert!(!request.whole_word);
        assert!(!request.regex);

        let result: FileSearchResult = serde_json::from_value(serde_json::json!({
            "workspaceId": "workspace_legacy",
            "path": "src/lib.rs",
            "name": "lib.rs",
            "kind": "file",
            "line": 1,
            "snippet": "needle"
        }))
        .unwrap();
        assert_eq!(result.match_start, None);
        assert_eq!(result.match_end, None);
        assert_eq!(result.matched_text, None);
        assert_eq!(result.snippet_match_start, None);
        assert_eq!(result.snippet_match_end, None);
    }
}
