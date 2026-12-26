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
