use vibex_core::{
    FileFormatRequest, FileFormatResponse, FileHexSliceRequest, FileHexSliceResponse,
    FileLinesWindowRequest, FileLinesWindowResponse, FileMutationRequest, FileReadRequest,
    FileReadResponse, FileSearchRequest, FileSearchResult, FileTreeEntry, FileTreeRequest,
    FileWriteBytesRequest, FileWriteBytesResponse, FileWriteRequest, WorkspaceId,
};

use crate::{BackendBound, BackendError, BackendFuture, MutationRequest};

pub trait FileBackend: BackendBound {
    /// Resolves an existing file or directory on the client's own machine.
    ///
    /// Native backends validate the path through the workspace file service.
    /// Remote backends return `None`: a server path is not a local path, even
    /// when a directory with the same name happens to exist on the client.
    fn resolve_local_path(
        &self,
        _workspace_id: WorkspaceId,
        _path: String,
    ) -> BackendFuture<'_, Option<std::path::PathBuf>> {
        Box::pin(async { Ok(None) })
    }

    fn file_tree(&self, request: FileTreeRequest) -> BackendFuture<'_, Vec<FileTreeEntry>>;

    fn search_files(&self, request: FileSearchRequest) -> BackendFuture<'_, Vec<FileSearchResult>>;

    fn read_file(&self, request: FileReadRequest) -> BackendFuture<'_, FileReadResponse>;

    fn read_file_hex_slice(
        &self,
        _request: FileHexSliceRequest,
    ) -> BackendFuture<'_, FileHexSliceResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "file_hex_slice_unavailable",
                "Hex slice inspection is unavailable on this backend",
            ))
        })
    }

    fn read_file_lines_window(
        &self,
        _request: FileLinesWindowRequest,
    ) -> BackendFuture<'_, FileLinesWindowResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "file_lines_window_unavailable",
                "Streaming line inspection is unavailable on this backend",
            ))
        })
    }

    /// Reads bounded raw bytes for a workspace-relative path.
    ///
    /// `read_file` returns a UTF-8 preview, which is enough for the editor but
    /// not for binary surfaces such as Markdown image assets. The desktop
    /// renders those locally from authoritative bytes, so the contract carries
    /// a byte-exact read.
    fn read_file_bytes(
        &self,
        workspace_id: WorkspaceId,
        path: String,
        max_bytes: usize,
    ) -> BackendFuture<'_, Vec<u8>>;

    fn write_file(
        &self,
        request: MutationRequest<FileWriteRequest>,
    ) -> BackendFuture<'_, FileReadResponse>;

    fn write_file_bytes(
        &self,
        _request: MutationRequest<FileWriteBytesRequest>,
    ) -> BackendFuture<'_, FileWriteBytesResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "file_write_bytes_unavailable",
                "Binary file writes are unavailable on this backend",
            ))
        })
    }

    fn create_directory(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry>;

    fn copy_path(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry>;

    fn rename_path(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry>;

    fn delete_path(&self, request: MutationRequest<FileMutationRequest>) -> BackendFuture<'_, ()>;

    fn trash_paths(
        &self,
        _workspace_id: WorkspaceId,
        _request: MutationRequest<Vec<String>>,
    ) -> BackendFuture<'_, usize> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "file_trash_unavailable",
                "Moving workspace files to Trash is unavailable on this backend",
            ))
        })
    }

    fn format_file(&self, _request: FileFormatRequest) -> BackendFuture<'_, FileFormatResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "file_format_unavailable",
                "Remote code formatting is unavailable on this backend",
            ))
        })
    }
}
