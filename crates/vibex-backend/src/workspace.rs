use serde::{Deserialize, Serialize};
use vibex_core::project_port::{
    ProjectPortChunk, ProjectPortChunkRequest, ProjectPortExportStartRequest,
    ProjectPortSetMovedRequest, ProjectPortTransferStatus,
};
use vibex_core::{
    OpenWorkspaceRequest, ProjectId, ProjectRecord, RemoteWorkspaceDirectoryListing,
    RenameProjectRequest, WorkspaceId, WorkspaceRecord,
};

use crate::{BackendBound, BackendFuture, MutationRequest};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSummary {
    pub project: ProjectRecord,
    pub workspace: WorkspaceRecord,
    /// The branch observed while the workspace list was produced. Native
    /// callers may leave this unset; remote summaries provide it for compact
    /// clients that mirror the desktop Worktree row.
    #[serde(default)]
    pub git_branch: Option<String>,
}

pub trait WorkspaceBackend: BackendBound {
    fn list_workspaces(&self) -> BackendFuture<'_, Vec<WorkspaceSummary>>;

    fn open_workspace(
        &self,
        request: MutationRequest<OpenWorkspaceRequest>,
    ) -> BackendFuture<'_, WorkspaceSummary>;

    fn get_workspace(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, WorkspaceSummary>;

    fn delete_workspace(&self, request: MutationRequest<WorkspaceId>) -> BackendFuture<'_, ()>;

    fn delete_project(&self, request: MutationRequest<ProjectId>) -> BackendFuture<'_, ()>;

    fn rename_project(
        &self,
        _request: MutationRequest<RenameProjectRequest>,
    ) -> BackendFuture<'_, ProjectRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "project_rename_unavailable",
                "project renaming is unavailable on this backend",
            ))
        })
    }

    /// Creates and resolves the authority's temporary session root.
    ///
    /// A temporary session has no published workspace, so the path must belong
    /// to the authority that will run the Agent rather than to the client.
    fn ensure_temporary_session_root(&self) -> BackendFuture<'_, String> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "temporary_session_root_unavailable",
                "temporary session roots are unavailable on this backend",
            ))
        })
    }

    /// Lists one directory of the authority's filesystem, so a paired client
    /// can pick a project root that exists where the Agent runs instead of
    /// one that only exists on the machine in front of the user. The
    /// authority bounds the listing with its configured browse roots;
    /// `path` of `None` lists the first root.
    fn browse_authority_directories(
        &self,
        _path: Option<String>,
    ) -> BackendFuture<'_, RemoteWorkspaceDirectoryListing> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "directory_browse_unavailable",
                "this backend cannot browse the authority's directories",
            ))
        })
    }

    /// Whether the authority can send one of its projects to this client
    /// (capability `project_port.v1`). The answer comes from what the
    /// authority advertised, never from a failed call, so a client hides the
    /// feature for an older authority instead of offering a broken one.
    fn supports_project_port(&self) -> bool {
        false
    }

    /// Starts packing a project on the authority; poll
    /// [`Self::project_port_export_status`] until it is ready.
    fn project_port_export_start(
        &self,
        _request: MutationRequest<ProjectPortExportStartRequest>,
    ) -> BackendFuture<'_, ProjectPortTransferStatus> {
        Box::pin(async { Err(project_port_unavailable()) })
    }

    fn project_port_export_status(
        &self,
        _transfer_id: String,
    ) -> BackendFuture<'_, ProjectPortTransferStatus> {
        Box::pin(async { Err(project_port_unavailable()) })
    }

    fn project_port_download_chunk(
        &self,
        _request: ProjectPortChunkRequest,
    ) -> BackendFuture<'_, ProjectPortChunk> {
        Box::pin(async { Err(project_port_unavailable()) })
    }

    /// Deletes a transfer and its staging on the authority.
    fn project_port_release(
        &self,
        _transfer_id: MutationRequest<String>,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async { Err(project_port_unavailable()) })
    }

    /// Whether the authority can finish a port in move mode (capability
    /// `project_port.move.v1`): archive its ported sessions only while they
    /// are unchanged, and mark the project as moved. Decided by what the
    /// authority advertised, like [`Self::supports_project_port`].
    fn supports_project_port_move(&self) -> bool {
        false
    }

    /// Sets or clears a project's "moved" marker on the authority and returns
    /// the updated project.
    fn project_port_set_moved(
        &self,
        _request: MutationRequest<ProjectPortSetMovedRequest>,
    ) -> BackendFuture<'_, ProjectRecord> {
        Box::pin(async { Err(project_port_move_unavailable()) })
    }
}

fn project_port_move_unavailable() -> crate::BackendError {
    crate::BackendError::unsupported(
        "project_port_move_unavailable",
        "this authority cannot finish a project move",
    )
}

fn project_port_unavailable() -> crate::BackendError {
    crate::BackendError::unsupported(
        "project_port_unavailable",
        "this authority cannot send projects to another machine",
    )
}
