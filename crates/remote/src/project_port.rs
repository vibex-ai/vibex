//! Source side of a Project Port (#46 Phase 2, capability `project_port.v1`).
//!
//! A paired device asks this runtime to pack one of its projects and then
//! downloads the snapshot chunk by chunk. Exporting hands over a whole tree,
//! ignored `.env` files included, so every call needs a `FullControl` device,
//! the only level that holds `MutateFile` + `MutateGit` (spec §C.2, no new
//! `RemoteActionClass`):
//!
//! - `ExportStart` and `Release` authorize `MutateFile` (a per-call
//!   permission row) and write their own mutation audit row.
//! - `ExportStatus` and `DownloadChunk` are read-only RPCs, authorized as
//!   `ReadProject` (aggregated per minute, like every read) plus an explicit
//!   `FullControl` check, so a 2 GiB download does not write 4,000 audit rows.
//!   The transfer itself is bound to the device and grant revision that
//!   started it, which an audited `ExportStart` established.
//!
//! Move mode (`project_port.move.v1`) adds `SetMoved`, which writes the
//! project's reversible "moved" marker. It is authorized like renaming a
//! project (`MutateFile`, audited per call) rather than as an export: it hides
//! a project, it hands nothing over. The matching session archive is an agent
//! RPC (`ArchiveSessionIfUnchanged`, `MutateAgentSession` like any archive).

use std::path::{Path, PathBuf};

use vibex_core::project_port::{
    ProjectPortExportStartRequest, ProjectPortTransferStatus, validate_transfer_id,
};
use vibex_core::remote::{
    RemoteProjectPortChunkRequest, RemoteProjectPortChunkResponse,
    RemoteProjectPortExportStartRequest, RemoteProjectPortReleaseResponse,
    RemoteProjectPortSetMovedRequest, RemoteProjectPortSetMovedResponse,
    RemoteProjectPortTransferRequest, RemoteProjectPortTransferResponse,
};
use vibex_core::{
    ErrorCategory, RemoteActionClass, RemoteAuditTargetKind, RemoteAuthContext,
    RemoteDevicePermissionLevel, RequestId, VibexError, VibexResult,
};
use vibex_db::{ManagedWorktreeRepository, RemoteDeviceRepository, WorkspaceRepository};
use vibex_workspace_snapshot::{ManagedWorktreeHint, PackOptions, TransferOwner};

use crate::{
    RemoteWorkbenchRuntime, audit_workbench_mutation, authorize_workbench_action,
    open_migrated_database, remote_payload_encode_error,
};

/// Directory under the runtime home that holds snapshot staging.
pub const PROJECT_PORT_STAGING_DIR_NAME: &str = "snapshot-staging";

fn full_control_required() -> VibexError {
    VibexError::new(
        ErrorCategory::Permission,
        "remote_permission_denied",
        "porting a project needs a device with full control",
    )
}

/// Authorizes `action` for `proof` and requires `FullControl`, then binds
/// the call to the device's current grant revision.
fn authorize(
    runtime: &RemoteWorkbenchRuntime,
    proof: vibex_core::RemoteAuthProof,
    action: RemoteActionClass,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<(RemoteAuthContext, TransferOwner)> {
    let auth = authorize_workbench_action(runtime, proof, action, request_id, correlation_id)?;
    if auth.permission_level != RemoteDevicePermissionLevel::FullControl {
        return Err(full_control_required());
    }
    let conn = open_migrated_database(&runtime.db_path)?;
    let device = RemoteDeviceRepository::get(&conn, &auth.device_id)?.ok_or_else(|| {
        VibexError::new(
            ErrorCategory::Permission,
            "remote_device_not_found",
            "the device is no longer paired",
        )
    })?;
    let owner = TransferOwner {
        device_id: auth.device_id.as_str().to_string(),
        grant_revision: device.detail.grant_revision,
    };
    Ok((auth, owner))
}

/// The project's checkout root and the worktrees the runtime manages.
fn project_source(
    runtime: &RemoteWorkbenchRuntime,
    request: &ProjectPortExportStartRequest,
) -> VibexResult<ProjectSource> {
    let conn = open_migrated_database(&runtime.db_path)?;
    let project =
        WorkspaceRepository::get_project(&conn, &request.project_id)?.ok_or_else(|| {
            VibexError::validation("project_not_found", "the project does not exist")
                .with_diagnostic("projectId", request.project_id.as_str().to_string())
        })?;
    let home = runtime.db_path.parent();
    if project.is_temporary() || vibex_core::is_bot_home_root_path(&project.root_path, home) {
        return Err(VibexError::validation(
            "project_port_project_unsupported",
            "temporary and Bot home projects cannot be ported",
        ));
    }
    let root = PathBuf::from(&project.root_path);
    if !root.is_dir() {
        return Err(VibexError::validation(
            "workspace_root_not_directory",
            "the project's root is not a directory on this runtime",
        )
        .with_diagnostic("path", project.root_path.clone()));
    }
    let managed: Vec<ManagedWorktreeHint> =
        ManagedWorktreeRepository::list_for_project(&conn, &project.id)?
            .into_iter()
            .filter(|worktree| worktree.closed_at_ms.is_none())
            .filter_map(|worktree| {
                let path = PathBuf::from(&worktree.worktree_path);
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(ManagedWorktreeHint { path, name })
            })
            .collect();
    // Sessions name their root by the path this runtime registered, which
    // can differ from the one git reports (a symlinked or 8.3-shortened
    // directory); the packer records every such spelling as an alias.
    let mut aliases: Vec<PathBuf> = vec![root.clone()];
    aliases.extend(
        WorkspaceRepository::list(&conn)?
            .into_iter()
            .filter(|(owner, _)| owner.id == project.id)
            .map(|(_, workspace)| PathBuf::from(workspace.root_path)),
    );
    aliases.extend(managed.iter().map(|hint| hint.path.clone()));
    Ok(ProjectSource {
        name: project.name,
        root,
        managed,
        aliases,
    })
}

struct ProjectSource {
    name: String,
    root: PathBuf,
    managed: Vec<ManagedWorktreeHint>,
    aliases: Vec<PathBuf>,
}

fn start_export(
    runtime: &RemoteWorkbenchRuntime,
    owner: TransferOwner,
    request: &ProjectPortExportStartRequest,
    source: ProjectSource,
) -> VibexResult<ProjectPortTransferStatus> {
    let exports = runtime.project_port();
    let mut options = PackOptions::new(exports.staging_root());
    options.project_id = Some(request.project_id.as_str().to_string());
    options.selection = request.selection.clone();
    options.managed_worktrees = source.managed;
    options.root_aliases = source.aliases;
    exports.start(owner, source.root, options)
}

pub(crate) fn export_start(
    runtime: &RemoteWorkbenchRuntime,
    request: RemoteProjectPortExportStartRequest,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<serde_json::Value> {
    let (auth, owner) = authorize(
        runtime,
        request.auth,
        RemoteActionClass::MutateFile,
        Some(request_id.clone()),
        correlation_id.clone(),
    )?;
    let project_id = request.request.project_id.as_str().to_string();
    let source = project_source(runtime, &request.request);
    let summary = match &source {
        Ok(source) => format!("Project export: {}", source.name),
        Err(_) => format!("Project export: {project_id}"),
    };
    let result = source.and_then(|source| start_export(runtime, owner, &request.request, source));
    audit_workbench_mutation(
        runtime,
        &auth,
        RemoteAuditTargetKind::WorkspaceFile,
        format!("project_port_export:{project_id}"),
        summary,
        result.is_ok(),
        Some(request_id),
        correlation_id,
    )?;
    serde_json::to_value(RemoteProjectPortTransferResponse { transfer: result? })
        .map_err(remote_payload_encode_error)
}

pub(crate) fn export_status(
    runtime: &RemoteWorkbenchRuntime,
    request: RemoteProjectPortTransferRequest,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<serde_json::Value> {
    request.request.validate()?;
    let (_, owner) = authorize(
        runtime,
        request.auth,
        RemoteActionClass::ReadProject,
        Some(request_id),
        correlation_id,
    )?;
    let transfer = runtime
        .project_port()
        .status(&owner, &request.request.transfer_id)?;
    serde_json::to_value(RemoteProjectPortTransferResponse { transfer })
        .map_err(remote_payload_encode_error)
}

pub(crate) fn download_chunk(
    runtime: &RemoteWorkbenchRuntime,
    request: RemoteProjectPortChunkRequest,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<serde_json::Value> {
    request.request.validate()?;
    let (_, owner) = authorize(
        runtime,
        request.auth,
        RemoteActionClass::ReadProject,
        Some(request_id),
        correlation_id,
    )?;
    let chunk = runtime.project_port().read_chunk(
        &owner,
        &request.request.transfer_id,
        &request.request.part_id,
        request.request.chunk_index,
    )?;
    serde_json::to_value(RemoteProjectPortChunkResponse { chunk })
        .map_err(remote_payload_encode_error)
}

pub(crate) fn release(
    runtime: &RemoteWorkbenchRuntime,
    request: RemoteProjectPortTransferRequest,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<serde_json::Value> {
    validate_transfer_id(&request.request.transfer_id)?;
    let (auth, owner) = authorize(
        runtime,
        request.auth,
        RemoteActionClass::MutateFile,
        Some(request_id.clone()),
        correlation_id.clone(),
    )?;
    let transfer_id = request.request.transfer_id;
    let result = runtime.project_port().release(&owner, &transfer_id);
    audit_workbench_mutation(
        runtime,
        &auth,
        RemoteAuditTargetKind::WorkspaceFile,
        format!("project_port_release:{transfer_id}"),
        "Project export released",
        result.is_ok(),
        Some(request_id),
        correlation_id,
    )?;
    serde_json::to_value(RemoteProjectPortReleaseResponse { released: result? })
        .map_err(remote_payload_encode_error)
}

/// Sets or clears the project's "moved" marker. Temporary and Bot home
/// projects never port, so they cannot be marked as moved either; clearing
/// is always allowed.
pub(crate) fn set_moved(
    runtime: &RemoteWorkbenchRuntime,
    request: RemoteProjectPortSetMovedRequest,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<serde_json::Value> {
    let label = request.request.validated_label()?;
    let auth = authorize_workbench_action(
        runtime,
        request.auth,
        RemoteActionClass::MutateFile,
        Some(request_id.clone()),
        correlation_id.clone(),
    )?;
    let project_id = request.request.project_id;
    let result = (|| {
        let conn = open_migrated_database(&runtime.db_path)?;
        let project = WorkspaceRepository::get_project(&conn, &project_id)?.ok_or_else(|| {
            VibexError::validation("project_not_found", "the project does not exist")
                .with_diagnostic("projectId", project_id.as_str().to_string())
        })?;
        let home = runtime.db_path.parent();
        if label.is_some()
            && (project.is_temporary()
                || vibex_core::is_bot_home_root_path(&project.root_path, home))
        {
            return Err(VibexError::validation(
                "project_port_project_unsupported",
                "temporary and Bot home projects cannot be ported",
            ));
        }
        WorkspaceRepository::set_project_moved(&conn, &project_id, label.as_deref())
    })();
    let summary = match &label {
        Some(label) => format!("Project moved to {label}"),
        None => "Project move marker cleared".to_string(),
    };
    audit_workbench_mutation(
        runtime,
        &auth,
        RemoteAuditTargetKind::WorkspaceFile,
        format!("project_port_moved:{}", project_id.as_str()),
        summary,
        result.is_ok(),
        Some(request_id),
        correlation_id,
    )?;
    serde_json::to_value(RemoteProjectPortSetMovedResponse { project: result? })
        .map_err(remote_payload_encode_error)
}

/// Snapshot staging under the runtime home derived from its database.
pub(crate) fn staging_root_for_database(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .map(|home| home.join(PROJECT_PORT_STAGING_DIR_NAME))
        .unwrap_or_else(|| PathBuf::from(PROJECT_PORT_STAGING_DIR_NAME))
}
