use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde::Serialize;
use serde::de::DeserializeOwned;
use vibex_backend::{
    AgentBackend, AgentModelOwnedCatalogRequest, BACKEND_CAPABILITY_SCHEMA_VERSION,
    BackendCapabilitySnapshot, BackendError, BackendEvent, BackendEventStream,
    BackendEventSubscription, BackendFacade, BackendFuture, BackendOperation, BackendRefetch,
    BackendResult, BrowserBackend, BrowserDialogResolution, BrowserFrameBatch,
    BrowserFrameSubscription, BrowserInputRequest, BrowserSessionOpenRequest,
    BrowserTabOpenRequest, BrowserTabSelection, BrowserViewportRequest, DeviceBackend,
    DomainCapabilities, FileBackend, GitBackend, ManagementBackend,
    ManagementProfileSelectionRequest, MutationRequest, RelayStatusSummary, SessionCatalogSync,
    SidebarBackend, TerminalBackend, TerminalFrameBatch, TerminalFrameSubscription,
    WorkspaceBackend, WorkspaceSummary,
};
use vibex_core::{
    AcpProviderCatalogListResponse, AcpProviderConfig, AcpProviderProfileUpdateRequest,
    AgentAuthCallbackForwardRequest, AgentAuthCallbackForwardResponse, AgentAuthCatalog,
    AgentAuthContext, AgentAuthContextAuthenticateRequest, AgentAuthContextAuthenticateResult,
    AgentAuthContextCancelAuthenticationRequest, AgentAuthContextId, AgentAuthContextLogoutPreview,
    AgentAuthContextLogoutRequest, AgentAuthContextMutationResult,
    AgentAuthContextRefreshModelsRequest, AgentAuthContextVerifyRequest,
    AgentAuthEnvironmentUpdateRequest, AgentAuthenticateRequest, AgentAuthenticateResult,
    AgentAuthenticationCancelRequest, AgentAuthenticationOperation, AgentAuthenticationOperationId,
    AgentCatalogListResponse, AgentCommandDiscoverRequest, AgentCommandDiscovery,
    AgentCommandExecuteRequest, AgentCommandExecuteResult, AgentId, AgentListRequest,
    AgentListResponse, AgentLogoutRequest, AgentManagedInstallState,
    AgentModelProviderProfileCreateRequest, AgentModelProviderProfileSecretValueRequest,
    AgentModelProviderProfileSecretValueResponse,
    AgentModelProviderProfileSecretValueUpdateRequest, AgentModelProviderProfileUpdateRequest,
    AgentNotificationIntent, AgentRefreshSnapshotRequest, AgentRefreshSnapshotResponse,
    AgentRuntimeOptionProbeRequest, AgentRuntimeOptionProbeResult, AgentSession,
    AgentSessionRuntimeSelectionState, AgentSnapshotEntry, AgentSubscriptionQuota,
    AgentSubscriptionQuotaList, AgentTimelineDisplaySettings, AgentUpdateConfigRequest,
    AgentUsageStatistics, AgentUsageStatisticsRequest, AutomationGraph,
    AutomationGraphCreateRequest, AutomationGraphDefinitionUpdateRequest, AutomationGraphId,
    AutomationGraphListRequest, AutomationGraphStatus, AutomationGraphUpdateRequest, AutomationRun,
    AutomationRunCancelRequest, AutomationRunListRequest, AutomationRunResumeRequest,
    AutomationRunStartRequest, AutomationRunStep, AutomationRunStepListRequest,
    BackupCreateOutcome, BackupCreatePayload, BackupInspectOutcome, BackupInspectPayload,
    BackupRestoreOutcome, BackupRestorePayload, BrowserActionRecord, BrowserAvailability,
    BrowserSession, BrowserSessionId, BrowserSessionSnapshot, BrowserTab, BrowserTabId,
    BrowserUnavailableReason, CancelAgentSessionRuntimeSwitchRequest, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, DiagnosticExportOutcome, DiagnosticExportPayload,
    DismissUiSurfaceRequest, FetchTimelineRequest, FileHexSliceRequest, FileHexSliceResponse,
    FileLinesWindowRequest, FileLinesWindowResponse, FileMutationRequest, FileReadRequest,
    FileReadResponse, FileSearchRequest, FileSearchResult, FileTreeEntry, FileTreeRequest,
    FileWriteRequest, ForkAgentSessionRequest, GetMessageSubmissionRequest,
    GitBranchCheckoutRequest, GitBranchCreateRequest, GitBranchListResponse, GitCommitDetail,
    GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest, GitDiffResponse,
    GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult, GitProjectEligibility,
    GitRebaseRequest, GitRebaseResult, GitRemoteActionRequest, GitRemoteActionResult,
    GitStageRequest, GitStashAction, GitStashDetail, GitStashDetailRequest, GitStashRequest,
    GitStashResult, GitStatusSummary, GitWorktreeArchiveRequest,
    GitWorktreeAssistanceSessionRequest, GitWorktreeConflictResolveRequest,
    GitWorktreeConflictStageRequest, GitWorktreeCreateRequest, GitWorktreeCreateResult,
    GitWorktreeDestructivePreflight, GitWorktreeDiscardRequest, GitWorktreeLifecycleSnapshot,
    GitWorktreeMergePlan, GitWorktreeMergeRequest, GitWorktreeOperationRecord,
    GitWorktreeOperationRequest, GitWorktreeReadinessRecord, GitWorktreeReadinessRequest,
    GitWorktreeRestoreRequest, ManagementSnapshotPayload, McpAppBridgeRequest,
    McpAppBridgeResponse, MessageSubmissionState, OpenWorkspaceRequest, ProjectId, ProjectRecord,
    ProjectWorkspaceSummary, ProviderConfiguredModel, ProviderHealthSummary,
    ProviderNativeExportApplyRequest, ProviderNativeExportApplyResult,
    ProviderNativeExportListRequest, ProviderNativeExportPreview,
    ProviderNativeExportPreviewRequest, ProviderNativeExportRecordSummary,
    ProviderNativeExportRollbackRequest, ProviderNativeExportRollbackResult,
    ProviderNativeImportCreateRequest, ProviderNativeImportCreateResult,
    ProviderNativeImportPreview, ProviderNativeImportPreviewRequest, ProviderProfile,
    ProviderProfileId, ProviderProfileSummary, ProviderRunHealthProbesRequest,
    ProviderRunHealthProbesResult, ProviderUsageListRequest, ProviderUsageSummary,
    ReadUiSurfaceHtmlRequest, ReadUiSurfaceHtmlResponse, ReadUiSurfaceSnapshotRequest,
    ReadUiSurfaceSnapshotResponse, RemoteActionClass, RemoteAgentAuthContextListRequest,
    RemoteAgentAuthContextListResponse, RemoteAgentAuthContextMutationResponse,
    RemoteAgentAuthLogoutPreviewRequest, RemoteAgentAuthLogoutPreviewResponse,
    RemoteAgentAuthMethodListRequest, RemoteAgentAuthMethodListResponse,
    RemoteAgentAuthenticateContextRequest, RemoteAgentAuthenticateContextResponse,
    RemoteAgentAuthenticationOperationRequest, RemoteAgentAuthenticationOperationResponse,
    RemoteAgentCancelContextAuthenticationRequest, RemoteAgentCancelRuntimeSwitchRequest,
    RemoteAgentCancelRuntimeSwitchResponse, RemoteAgentComposerDraftRequest,
    RemoteAgentComposerDraftResponse, RemoteAgentCreateSessionRequest,
    RemoteAgentCreateSessionResponse, RemoteAgentCreateTerminalSessionRequest,
    RemoteAgentCreateTerminalSessionResponse, RemoteAgentDeepLinkResolveRequest,
    RemoteAgentDeepLinkResolveResponse, RemoteAgentDismissUiSurfaceRequest,
    RemoteAgentDismissUiSurfaceResponse, RemoteAgentDownloadSessionCloneArtifactChunkRequest,
    RemoteAgentDownloadSessionCloneArtifactChunkResponse,
    RemoteAgentExportSessionCloneBundleRequest, RemoteAgentExportSessionCloneBundleResponse,
    RemoteAgentForkSessionRequest, RemoteAgentForkSessionResponse,
    RemoteAgentForwardAuthCallbackRequest, RemoteAgentForwardAuthCallbackResponse,
    RemoteAgentImportSessionCloneBundleRequest, RemoteAgentImportSessionCloneBundleResponse,
    RemoteAgentInterruptRequest, RemoteAgentInterruptResponse, RemoteAgentLogoutAuthContextRequest,
    RemoteAgentMessageSubmissionRequest, RemoteAgentMessageSubmissionResponse,
    RemoteAgentNativeSteeringSupportedRequest, RemoteAgentNativeSteeringSupportedResponse,
    RemoteAgentProxyMcpAppBridgeRequest, RemoteAgentProxyMcpAppBridgeResponse,
    RemoteAgentReadUiSurfaceHtmlRequest, RemoteAgentReadUiSurfaceHtmlResponse,
    RemoteAgentReadUiSurfaceSnapshotRequest, RemoteAgentReadUiSurfaceSnapshotResponse,
    RemoteAgentRefreshAuthModelsRequest, RemoteAgentRenameSessionRequest,
    RemoteAgentRenameSessionResponse, RemoteAgentReplaceUserMessageRequest,
    RemoteAgentReplaceUserMessageResponse, RemoteAgentRequest,
    RemoteAgentResolveElicitationRequest, RemoteAgentResolveElicitationResponse,
    RemoteAgentResolvePermissionRequest, RemoteAgentResolvePermissionResponse,
    RemoteAgentRestartTerminalSessionResponse, RemoteAgentRuntimeOptionsRequest,
    RemoteAgentRuntimeOptionsResponse, RemoteAgentRuntimeSelectionRequest,
    RemoteAgentRuntimeSelectionResponse, RemoteAgentSendMessageRequest,
    RemoteAgentSendMessageResponse, RemoteAgentSessionActionRequest,
    RemoteAgentSessionActionResponse, RemoteAgentSessionDetailRequest,
    RemoteAgentSessionDetailResponse, RemoteAgentSessionListRequest,
    RemoteAgentSessionListResponse, RemoteAgentSetDesiredRuntimeRequest,
    RemoteAgentSetDesiredRuntimeResponse, RemoteAgentSetUiSurfacePinnedRequest,
    RemoteAgentSetUiSurfacePinnedResponse, RemoteAgentSteerMessageRequest,
    RemoteAgentSteerMessageResponse, RemoteAgentSubmitUiSurfaceRequest,
    RemoteAgentSubmitUiSurfaceResponse, RemoteAgentTimelineDisplaySettingsRequest,
    RemoteAgentTimelineDisplaySettingsResponse, RemoteAgentTimelineFetchRequest,
    RemoteAgentTimelineFetchResponse, RemoteAgentTimelineItemFetchRequest,
    RemoteAgentTimelineItemFetchResponse, RemoteAgentTurnIndexFetchRequest,
    RemoteAgentTurnIndexFetchResponse, RemoteAgentUnarchiveSessionResponse,
    RemoteAgentUploadSessionCloneArtifactChunkRequest,
    RemoteAgentUploadSessionCloneArtifactChunkResponse, RemoteAgentVerifyAuthContextRequest,
    RemoteAuditListRequest, RemoteAuditRecord, RemoteAuthProof, RemoteCreatePairingCodeRequest,
    RemoteCreatePairingCodeResponse, RemoteCreatePairingOfferRequest,
    RemoteCreatePairingOfferResponse, RemoteDeepLinkResolution,
    RemoteDeviceCancelPairingOfferRequest, RemoteDeviceCreatePairingOfferRequest,
    RemoteDeviceDetail, RemoteDeviceListRequest, RemoteDeviceListResponse, RemoteDeviceRequest,
    RemoteDeviceRevokeRequest, RemoteFileCopyResponse, RemoteFileCreateDirectoryResponse,
    RemoteFileDeleteResponse, RemoteFileMutationRequest, RemoteFileReadHexSliceRequest,
    RemoteFileReadHexSliceResponse, RemoteFileReadLinesWindowRequest,
    RemoteFileReadLinesWindowResponse, RemoteFileReadRequest, RemoteFileReadResponse,
    RemoteFileRenameResponse, RemoteFileSearchRequest, RemoteFileSearchResponse,
    RemoteFileTreeRequest, RemoteFileTreeResponse, RemoteFileWriteRequest, RemoteFileWriteResponse,
    RemoteGitBlameRequest, RemoteGitBlameResponse, RemoteGitBranchCheckoutRequest,
    RemoteGitBranchCreateRequest, RemoteGitBranchListRequest, RemoteGitBranchListResponse,
    RemoteGitCommitDetailRequest, RemoteGitCommitDetailResponse, RemoteGitCommitRequest,
    RemoteGitCommitResponse, RemoteGitDiffRequest, RemoteGitDiffResponse, RemoteGitHistoryRequest,
    RemoteGitHistoryResponse, RemoteGitMergeRequest, RemoteGitMergeResponse,
    RemoteGitRebaseRequest, RemoteGitRebaseResponse, RemoteGitRemoteActionRequest,
    RemoteGitRemoteActionResponse, RemoteGitStageRequest, RemoteGitStashDetailRequest,
    RemoteGitStashDetailResponse, RemoteGitStashRequest, RemoteGitStashResponse,
    RemoteGitStatusMutationResponse, RemoteGitStatusRequest, RemoteGitStatusResponse,
    RemoteGitWorktreeEligibilityRequest, RemoteGitWorktreeEligibilityResponse,
    RemoteGitWorktreeRenameBranchRequest, RemoteGitWorktreeSnapshotRequest,
    RemoteGitWorktreeSnapshotResponse, RemoteOperationKind, RemotePairingOfferSummary,
    RemoteProviderHealthSummaryListRequest, RemoteProviderHealthSummaryListResponse,
    RemoteProviderManagementSnapshot, RemoteProviderRequest, RemoteProviderRunHealthProbesRequest,
    RemoteProviderRunHealthProbesResponse, RemoteRenameDeviceRequest, RemoteRevokeDeviceRequest,
    RemoteTerminalCreateRequest, RemoteTerminalCreateResponse, RemoteTerminalKillRequest,
    RemoteTerminalKillResponse, RemoteTerminalListRequest, RemoteTerminalListResponse,
    RemoteTerminalResizeRequest, RemoteTerminalResizeResponse, RemoteTerminalSnapshotRequest,
    RemoteTerminalSnapshotResponse, RemoteTerminalWriteRequest, RemoteTerminalWriteResponse,
    RemoteWorkbenchBrowseDirectoriesRequest, RemoteWorkbenchBrowseDirectoriesResponse,
    RemoteWorkbenchDeleteProjectRequest, RemoteWorkbenchDeleteWorkspaceRequest,
    RemoteWorkbenchDeleteWorkspaceResponse, RemoteWorkbenchListWorkspacesRequest,
    RemoteWorkbenchListWorkspacesResponse, RemoteWorkbenchOpenWorkspaceRequest,
    RemoteWorkbenchOpenWorkspaceResponse, RemoteWorkbenchRenameProjectRequest,
    RemoteWorkbenchRenameProjectResponse, RemoteWorkbenchRequest,
    RemoteWorkbenchTemporarySessionRootRequest, RemoteWorkbenchTemporarySessionRootResponse,
    RemoteWorkspaceDirectoryListing, RenameAgentSessionRequest, RenameProjectRequest,
    ReplaceUserMessagePayload, ResolveElicitationRequest, ResolvePermissionRequest,
    ScheduledTaskAttentionListRequest, ScheduledTaskAttentionSummary,
    ScheduledTaskAuditListRequest, ScheduledTaskAuditRecord, ScheduledTaskCreateRequest,
    ScheduledTaskId, ScheduledTaskListRequest, ScheduledTaskRun, ScheduledTaskRunListRequest,
    ScheduledTaskUpdateRequest, SendAgentMessageRequest, SessionRuntimeOptionCatalog,
    SetDesiredAgentSessionRuntimeRequest, SetUiSurfacePinnedRequest, SubmitUiSurfaceRequest,
    TerminalCreateRequest, TerminalId, TerminalResizeRequest, TerminalSession, TerminalSnapshot,
    TerminalWriteRequest, TimelineItem, TimelineLiveEvent, TimelinePage, VibexSessionId,
    WorkspaceId,
};

use crate::binary::{
    ChunkedFileReceiver, DEFAULT_FILE_CHUNK_BYTES, DEFAULT_MAX_FILE_TRANSFER_BYTES, FileChunkSink,
    TerminalBinaryBuffer,
};
use crate::sync::SyncDecision;
#[cfg(all(test, not(target_family = "wasm")))]
use crate::transport::DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS;
use crate::transport::{
    AutoRemoteTransport, DirectWebSocketTransport, RelayE2eeTransport, RemoteConnectionState,
    RemoteInboundEvent, RemoteLifecycleSignal, RemoteTransport, RemoteTransportEvent,
};
#[cfg(not(target_family = "wasm"))]
use crate::transport::{RemoteRpcGate, RemoteRpcPriority};

/// Retries after `remote_rpc_concurrency_limit` (for instance when a server
/// configures a lower per-connection ceiling, or other clients share it). The
/// gateway refuses such a request before dispatching any handler, so retrying
/// is safe for both reads and mutations.
#[cfg(not(target_family = "wasm"))]
const REMOTE_RPC_CONCURRENCY_RETRY_ATTEMPTS: u32 = 5;
#[cfg(not(target_family = "wasm"))]
const REMOTE_RPC_CONCURRENCY_RETRY_BASE_MS: u64 = 250;
#[cfg(not(target_family = "wasm"))]
const REMOTE_RPC_CONCURRENCY_RETRY_MAX_MS: u64 = 8_000;

/// The wait before retry `attempt` (0-based): 250 ms doubling up to 8 s, then
/// spread by ±50 % so clients refused together do not retry together.
#[cfg(not(target_family = "wasm"))]
fn concurrency_retry_delay(attempt: u32, jitter: u32) -> std::time::Duration {
    let base = REMOTE_RPC_CONCURRENCY_RETRY_BASE_MS
        .saturating_mul(1_u64 << attempt.min(16))
        .min(REMOTE_RPC_CONCURRENCY_RETRY_MAX_MS);
    // `jitter` maps uniformly onto [0.5, 1.5) of the base delay.
    let spread = base * u64::from(jitter) / (u64::from(u32::MAX) + 1);
    std::time::Duration::from_millis(base / 2 + spread)
}

/// Typed remote adapter over one transport.  It owns no domain authority; all
/// mutations are delegated to the PC RemoteGateway through the shared v2 RPC
/// envelope.
pub struct WebRemoteBackend {
    transport: Arc<dyn RemoteTransport>,
    capabilities: Arc<Mutex<BackendCapabilitySnapshot>>,
    unknown_mutation_queries: Arc<Mutex<BTreeMap<String, UnknownMutationQuery>>>,
    disconnect_drain: Arc<Mutex<DisconnectDrainState>>,
    /// The connection's RPC gate, shared with every backend on the same
    /// transport (see `RemoteTransport::rpc_gate`).
    #[cfg(not(target_family = "wasm"))]
    rpc_gate: Arc<RemoteRpcGate>,
    /// The connection's catalogue mirror, shared like the gate (see
    /// `RemoteTransport::session_catalog`).
    session_catalog: Arc<crate::SessionCatalogMirror>,
    /// Offers dismissed via the legacy `MarkInboxState` fallback against older
    /// remote runtimes that do not yet recognize `RemoteBotAction::DismissOffer`.
    fallback_dismissed_offers: Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>,
    /// Set once a remote runtime omits `search_notice` for a non-ASCII or
    /// short MCP market query, enabling client-side ASCII keyword expansion
    /// against older `vibex-server` / local-attached runtimes.
    legacy_mcp_market_search: Arc<AtomicBool>,
    /// Monotonic per-(terminal, generation) sequence counter for low-latency
    /// binary `TerminalInput` frames.
    terminal_input_sequences: Arc<Mutex<BTreeMap<(String, u64), u64>>>,
    auth: RemoteAuthProof,
}

#[derive(Default)]
struct DisconnectDrainState {
    active: usize,
    waiters: Vec<futures_channel::oneshot::Sender<()>>,
}

/// Guard that defers [`WebRemoteBackend::disconnect`] while an in-flight
/// remote submission sequence (such as `create_session` followed by
/// `send_message_with_mentions`) finishes delivering to the remote authority.
pub struct RemoteDisconnectGuard {
    state: Arc<Mutex<DisconnectDrainState>>,
}

impl Drop for RemoteDisconnectGuard {
    fn drop(&mut self) {
        let waiters = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.active = state.active.saturating_sub(1);
            if state.active == 0 {
                std::mem::take(&mut state.waiters)
            } else {
                Vec::new()
            }
        };
        for waiter in waiters {
            let _ = waiter.send(());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UnknownMutationQuery {
    AgentMessage(GetMessageSubmissionRequest),
}

#[cfg(not(target_family = "wasm"))]
const MAX_REMOTE_INLINE_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

#[cfg(not(target_family = "wasm"))]
fn remote_inline_image_mime_from_extension(path: &std::path::Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "tif" | "tiff" => Some("image/tiff"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

#[cfg(not(target_family = "wasm"))]
fn remote_inline_image_path_and_mime(
    attachment: &vibex_core::MessageAttachment,
) -> Option<(std::path::PathBuf, String)> {
    let uri = attachment.uri.as_deref()?.trim();
    if uri.is_empty()
        || uri.starts_with("data:")
        || uri.starts_with("http://")
        || uri.starts_with("https://")
        || uri.starts_with(vibex_core::UI_SURFACE_QUOTE_URI_PREFIX)
        || uri.starts_with(vibex_core::INLINE_ATTACHMENT_URI_PREFIX)
    {
        return None;
    }
    let path = if let Some(decoded) = vibex_core::local_path_from_file_uri(uri) {
        decoded
    } else if std::path::Path::new(uri).is_absolute() {
        std::path::PathBuf::from(uri)
    } else {
        return None;
    };
    let mime = if vibex_core::is_pasted_text_attachment(attachment) {
        vibex_core::PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()
    } else {
        attachment
            .mime_type
            .as_deref()
            .map(str::trim)
            .filter(|value| value.to_ascii_lowercase().starts_with("image/"))
            .map(|value| value.to_ascii_lowercase())
            .or_else(|| remote_inline_image_mime_from_extension(&path).map(str::to_string))?
    };
    Some((path, mime))
}

#[cfg(not(target_family = "wasm"))]
fn read_local_inline_image_bytes(path: &std::path::Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let pre_meta = std::fs::metadata(path).ok()?;
    if !pre_meta.is_file() || pre_meta.len() == 0 || pre_meta.len() > max_bytes {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let opened_meta = file.metadata().ok()?;
    if !opened_meta.is_file() || opened_meta.len() == 0 || opened_meta.len() > max_bytes {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
            return None;
        }
    }
    let initial_cap = usize::try_from(opened_meta.len().min(max_bytes).min(64 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || (bytes.len() as u64) > max_bytes {
        return None;
    }
    Some(bytes)
}

/// Encodes client-local image `file://` attachments into `data:image/...;base64,...`
/// URIs before they cross the Remote v2 wire.
///
/// A remote host cannot read paths inside the client machine's local filesystem
/// (such as `<client_home>/clipboard-attachments/...`). Carrying the image bytes
/// inline lets both the remote host's desktop UI and its agent providers read
/// the picture, while leaving remote-workspace or non-image references untouched.
#[cfg(not(target_family = "wasm"))]
async fn inline_local_image_attachments(attachments: &mut [vibex_core::MessageAttachment]) {
    for attachment in attachments.iter_mut() {
        let Some((path, mime)) = remote_inline_image_path_and_mime(attachment) else {
            continue;
        };
        let Ok(Some(bytes)) = tokio::task::spawn_blocking(move || {
            read_local_inline_image_bytes(&path, MAX_REMOTE_INLINE_IMAGE_BYTES)
        })
        .await
        else {
            continue;
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        attachment.uri = Some(format!("data:{mime};base64,{encoded}"));
        if attachment
            .mime_type
            .as_deref()
            .is_none_or(|value| value.trim().is_empty())
        {
            attachment.mime_type = Some(mime);
        }
    }
}

#[cfg(target_family = "wasm")]
async fn inline_local_image_attachments(_attachments: &mut [vibex_core::MessageAttachment]) {}

async fn inline_local_image_attachments_in_sidebar_mutation(
    backend: &WebRemoteBackend,
    mutation: &mut vibex_core::RemoteSidebarOrganizationMutation,
) {
    match mutation {
        vibex_core::RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
            attachments, ..
        }
        | vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend { attachments, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
            attachments, ..
        } => {
            inline_local_image_attachments(attachments).await;
            backend
                .stage_local_non_inlined_attachments(attachments)
                .await;
        }
        _ => {}
    }
}

impl Clone for WebRemoteBackend {
    fn clone(&self) -> Self {
        Self {
            transport: self.transport.clone(),
            capabilities: self.capabilities.clone(),
            unknown_mutation_queries: self.unknown_mutation_queries.clone(),
            disconnect_drain: self.disconnect_drain.clone(),
            #[cfg(not(target_family = "wasm"))]
            rpc_gate: self.rpc_gate.clone(),
            session_catalog: self.session_catalog.clone(),
            fallback_dismissed_offers: self.fallback_dismissed_offers.clone(),
            legacy_mcp_market_search: self.legacy_mcp_market_search.clone(),
            terminal_input_sequences: self.terminal_input_sequences.clone(),
            auth: self.auth.clone(),
        }
    }
}

impl WebRemoteBackend {
    pub fn new(transport: Arc<dyn RemoteTransport>, auth: RemoteAuthProof) -> Self {
        Self {
            #[cfg(not(target_family = "wasm"))]
            rpc_gate: transport.rpc_gate().unwrap_or_default(),
            session_catalog: transport.session_catalog().unwrap_or_default(),
            transport,
            capabilities: Arc::new(Mutex::new(remote_capabilities(None))),
            unknown_mutation_queries: Arc::new(Mutex::new(BTreeMap::new())),
            disconnect_drain: Arc::new(Mutex::new(DisconnectDrainState::default())),
            fallback_dismissed_offers: Arc::new(Mutex::new(BTreeMap::new())),
            legacy_mcp_market_search: Arc::new(AtomicBool::new(false)),
            terminal_input_sequences: Arc::new(Mutex::new(BTreeMap::new())),
            auth,
        }
    }

    async fn search_mcp_market_rpc(
        &self,
        request: vibex_core::McpMarketSearchRequest,
    ) -> BackendResult<vibex_core::McpMarketSearchResponse> {
        let payload = RemoteProviderRequest::McpMarketSearch(
            vibex_core::RemoteProviderMcpMarketSearchRequest {
                auth: self.auth(),
                request,
            },
        );
        // A catalog search reaches several remote sources, so it gets the
        // long-running class rather than the standard round-trip budget.
        let value = self
            .rpc(
                RemoteOperationKind::ProviderSettings,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await?;
        Ok(decode::<vibex_core::RemoteProviderMcpMarketSearchResponse>(value)?.result)
    }

    async fn search_mcp_market_expanded_legacy(
        &self,
        request: &vibex_core::McpMarketSearchRequest,
        plan: &vibex_core::McpQueryPlan,
    ) -> BackendResult<vibex_core::McpMarketSearchResponse> {
        if plan.upstream_queries.len() == 1 {
            let mut rewritten = request.clone();
            rewritten.query = Some(plan.upstream_queries[0].clone());
            let mut response = self.search_mcp_market_rpc(rewritten).await?;
            response.entries.sort_by(|a, b| {
                vibex_core::expanded_entry_boost(b, plan)
                    .cmp(&vibex_core::expanded_entry_boost(a, plan))
            });
            response.effective_queries = plan.effective_queries();
            response.search_notice = plan.notice;
            return Ok(response);
        }

        let limit = request.limit.unwrap_or(20).clamp(1, 500) as usize;
        let offset = request.offset.unwrap_or(0) as usize;
        let futures = plan.upstream_queries.iter().map(|term| {
            let sub_request = vibex_core::McpMarketSearchRequest {
                query: Some(term.clone()),
                limit: Some(100),
                offset: Some(0),
                cursor: None,
                transport: request.transport,
            };
            self.search_mcp_market_rpc(sub_request)
        });
        let results = futures_util::future::join_all(futures).await;

        let mut batches = Vec::with_capacity(results.len());
        let mut first_error = None;
        let mut succeeded = 0usize;
        for result in results {
            match result {
                Ok(page) => {
                    succeeded += 1;
                    batches.push(page.entries);
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    batches.push(Vec::new());
                }
            }
        }
        if succeeded == 0
            && let Some(error) = first_error
        {
            return Err(error);
        }

        let merged = vibex_core::merge_expanded_mcp_entries(batches, plan, request.transport);
        let total_matches = merged.len();
        let window = merged
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect::<Vec<_>>();
        let has_more = total_matches > offset + window.len();
        Ok(vibex_core::McpMarketSearchResponse {
            entries: window,
            has_more,
            next_cursor: None,
            total_matches,
            total_is_exact: true,
            effective_queries: plan.effective_queries(),
            search_notice: plan.notice,
        })
    }

    fn record_fallback_dismissed_offer(&self, bot_id: &vibex_core::BotId, offer_key: &str) {
        if let Ok(mut dismissed) = self.fallback_dismissed_offers.lock() {
            dismissed
                .entry(bot_id.as_str().to_string())
                .or_default()
                .insert(offer_key.to_string());
        }
    }

    fn filter_fallback_dismissed_offers(&self, status: &mut vibex_core::BotStatusSnapshot) {
        let Ok(dismissed) = self.fallback_dismissed_offers.lock() else {
            return;
        };
        let Some(offer_ids) = dismissed.get(status.bot.id.as_str()) else {
            return;
        };
        status
            .pending_offers
            .retain(|card| !offer_ids.contains(&card.offer_id));
    }

    /// Whether the connected runtime answers `ListSessionsSince`.
    pub fn supports_catalog_delta(&self) -> bool {
        self.transport.server_info().is_some_and(|info| {
            info.capabilities
                .iter()
                .any(|capability| capability == vibex_core::REMOTE_CAPABILITY_CATALOG_DELTA_V1)
        })
    }

    /// Whether the connected runtime replays what a resubscription missed.
    pub fn supports_event_replay(&self) -> bool {
        self.transport.server_info().is_some_and(|info| {
            info.capabilities
                .iter()
                .any(|capability| capability == vibex_core::REMOTE_CAPABILITY_EVENT_REPLAY_V1)
        })
    }

    /// Capabilities advertised by the connected remote runtime during hello.
    pub fn server_capabilities(&self) -> Vec<String> {
        self.transport
            .server_info()
            .map(|info| info.capabilities)
            .unwrap_or_default()
    }

    pub fn from_direct(transport: DirectWebSocketTransport) -> Self {
        let auth = transport.config().auth.clone();
        Self::new(Arc::new(transport), auth)
    }

    pub fn from_relay(transport: RelayE2eeTransport) -> Self {
        let auth = transport.config().remote.auth.clone();
        Self::new(Arc::new(transport), auth)
    }

    pub fn from_auto(transport: AutoRemoteTransport) -> Self {
        let auth = transport.config().remote.auth.clone();
        Self::new(Arc::new(transport), auth)
    }

    pub fn transport(&self) -> &Arc<dyn RemoteTransport> {
        &self.transport
    }

    /// Uploads client-local non-inlined `file://` attachments (such as PDFs,
    /// logs, source files, archives, or >10 MiB images) in bounded chunks onto
    /// the remote runtime's staged attachment directory and rewrites their URI
    /// to the remote host's `file://` path so remote Agents can read them.
    #[cfg(not(target_family = "wasm"))]
    async fn stage_local_non_inlined_attachments(
        &self,
        attachments: &mut [vibex_core::MessageAttachment],
    ) {
        const MAX_STAGED_BYTES: u64 = 64 * 1024 * 1024;
        const CHUNK_BYTES: usize = 512 * 1024;

        for attachment in attachments.iter_mut() {
            let Some(uri) = attachment.uri.as_deref().map(str::trim) else {
                continue;
            };
            if uri.is_empty()
                || uri.starts_with("data:")
                || uri.starts_with("http://")
                || uri.starts_with("https://")
                || uri.starts_with(vibex_core::UI_SURFACE_QUOTE_URI_PREFIX)
                || uri.starts_with(vibex_core::INLINE_ATTACHMENT_URI_PREFIX)
            {
                continue;
            }
            let local_path = if let Some(decoded) = vibex_core::local_path_from_file_uri(uri) {
                decoded
            } else if std::path::Path::new(uri).is_absolute() {
                std::path::PathBuf::from(uri)
            } else {
                continue;
            };
            let path_for_read = local_path.clone();
            let Ok(Some(bytes)) = tokio::task::spawn_blocking(move || {
                read_local_inline_image_bytes(&path_for_read, MAX_STAGED_BYTES)
            })
            .await
            else {
                continue;
            };
            let filename = local_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("attachment")
                .to_string();
            let upload_id = vibex_core::RequestId::new()
                .as_str()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(48)
                .collect::<String>();
            let total_bytes = bytes.len() as u64;
            let mut offset = 0usize;
            let mut remote_file_uri = None;
            while offset < bytes.len() {
                let end = (offset + CHUNK_BYTES).min(bytes.len());
                let chunk_b64 =
                    base64::engine::general_purpose::STANDARD.encode(&bytes[offset..end]);
                let req = RemoteAgentRequest::StageAttachment(
                    vibex_core::RemoteAgentStageAttachmentRequest {
                        auth: self.auth(),
                        upload_id: upload_id.clone(),
                        filename: filename.clone(),
                        mime_type: attachment.mime_type.clone(),
                        offset: offset as u64,
                        total_bytes,
                        bytes_base64: chunk_b64,
                    },
                );
                let key = format!("stage-att:{upload_id}:{offset}");
                match self
                    .rpc(
                        RemoteOperationKind::AgentSession,
                        req,
                        Some(vibex_core::RequestId::new()),
                        Some((&key, None, None)),
                        vibex_core::RemoteTimeoutClass::LongRunning,
                    )
                    .await
                {
                    Ok(val) => {
                        if let Ok(resp) =
                            decode::<vibex_core::RemoteAgentStageAttachmentResponse>(val)
                        {
                            remote_file_uri = Some(resp.file_uri);
                        } else {
                            remote_file_uri = None;
                            break;
                        }
                    }
                    Err(_) => {
                        remote_file_uri = None;
                        break;
                    }
                }
                offset = end;
            }
            if let Some(file_uri) = remote_file_uri {
                attachment.uri = Some(file_uri);
            }
        }
    }

    #[cfg(target_family = "wasm")]
    async fn stage_local_non_inlined_attachments(
        &self,
        _attachments: &mut [vibex_core::MessageAttachment],
    ) {
    }

    /// Reads only the timeline items a client missed.
    ///
    /// A reconnect or a lagged event queue used to answer with a full cold
    /// window. The authority already exposes a bounded catch-up page, so the
    /// client asks from the last sequence it rendered and applies the delta.
    /// `compacted` means the authority no longer holds that range; the caller
    /// then replaces the projection instead of patching it. So does a backlog
    /// longer than eight bounded pages (`agent_timeline_catch_up_truncated`):
    /// a newest window is cheaper than walking it, and returning what was read
    /// would look like the whole delta.
    pub async fn catch_up_timeline(
        &self,
        session_id: VibexSessionId,
        after_sequence: i64,
        limit: u32,
    ) -> BackendResult<Vec<TimelineLiveEvent>> {
        let mut after_sequence = after_sequence.max(0);
        let mut events = Vec::new();
        let mut complete = false;
        for _ in 0..8 {
            let payload = RemoteAgentRequest::CatchUp(vibex_core::RemoteAgentCatchUpRequest {
                auth: self.auth(),
                cursors: vec![vibex_core::RemoteAgentTimelineCursor {
                    session_id: session_id.clone(),
                    after_sequence,
                }],
                limit: Some(limit),
                max_bytes: Some(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES),
            });
            let value = self
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let response: vibex_core::RemoteAgentCatchUpResponse = decode(value)?;
            if response.compacted {
                return Err(BackendError::conflict(
                    "agent_timeline_catch_up_compacted",
                    "the authority no longer holds the timeline range this client missed",
                ));
            }
            let page_len = response.events.len();
            for envelope in response.events {
                let Some(payload) = envelope.payload else {
                    continue;
                };
                let event: TimelineLiveEvent = serde_json::from_value(payload).map_err(|_| {
                    BackendError::failed(
                        "agent_timeline_catch_up_invalid",
                        "a catch-up event did not carry a timeline item",
                    )
                })?;
                events.push(event);
            }
            let next = response
                .next_cursors
                .first()
                .map(|cursor| cursor.after_sequence)
                .unwrap_or(after_sequence);
            // A runtime that bounds the answer by bytes says whether more is
            // due; an older one only clamps each page, so a short page is not
            // proof of the end and only an empty one is.
            let more = response.has_more.unwrap_or(page_len > 0);
            if !more {
                complete = true;
                break;
            }
            if next <= after_sequence {
                break;
            }
            after_sequence = next;
        }
        if !complete {
            return Err(BackendError::conflict(
                "agent_timeline_catch_up_truncated",
                "the missed timeline is longer than one catch-up reads",
            ));
        }
        Ok(events)
    }

    /// Replaces what this connection streams without reconnecting.
    ///
    /// The subscription is a complete statement: the caller lists the topics
    /// it wants and, for the timeline, the sessions it is looking at. Cursors
    /// are deliberately empty — this is a scope change on a live socket, not a
    /// handoff, so the server must not answer with a resync.
    pub async fn update_live_subscription(
        &self,
        topics: Vec<String>,
        session_ids: Option<Vec<VibexSessionId>>,
    ) -> BackendResult<()> {
        self.transport
            .update_subscription(vibex_core::RemoteSubscribeRequestV2 {
                subscription_id: "subscription_mobile".to_string(),
                topics,
                session_ids,
                cursors: Vec::new(),
                replay: None,
            })
            .await?;
        Ok(())
    }

    /// Downloads a bounded workspace-relative file through the v2 binary
    /// attachment channel. The desktop remains the only filesystem authority.
    pub async fn download_file(
        &self,
        workspace_id: vibex_core::WorkspaceId,
        path: String,
    ) -> BackendResult<Vec<u8>> {
        let attachment_id = vibex_core::RequestId::new().into_string();
        let generation = self.transport.state().session_epoch.unwrap_or(0);
        let result = async {
            let accepted = self
                .transport
                .attach(vibex_core::RemoteAttachRequestV2 {
                    attachment_id: attachment_id.clone(),
                    kind: vibex_core::RemoteAttachmentKind::FileTransfer,
                    resource_id: path,
                    scope_id: Some(workspace_id.as_str().to_string()),
                    generation,
                    // A new file stream starts at sequence zero; the gateway
                    // still reports the next cursor as one in its acceptance.
                    after_sequence: 0,
                })
                .await?;
            if accepted.generation != self.transport.state().session_epoch.unwrap_or(0) {
                return Err(BackendError::conflict(
                    "remote_file_generation_changed",
                    "the remote file changed while it was being requested",
                ));
            }
            let sink = MemoryFileChunkSink::default();
            let mut receiver = ChunkedFileReceiver::new(
                attachment_id.clone(),
                DEFAULT_MAX_FILE_TRANSFER_BYTES,
                DEFAULT_FILE_CHUNK_BYTES,
                sink,
            )
            .map_err(|error| {
                BackendError::failed("remote_file_receiver_invalid", format!("{error:?}"))
            })?;
            loop {
                #[cfg(not(target_family = "wasm"))]
                let next_event = crate::transport::timeout_future(
                    std::time::Duration::from_secs(30),
                    self.transport
                        .next_binary_event_for(Some(attachment_id.clone())),
                )
                .await
                .ok_or_else(|| {
                    BackendError::offline(
                        "remote_file_transfer_timeout",
                        "timed out waiting for the next remote file transfer chunk",
                    )
                })??;
                #[cfg(target_family = "wasm")]
                let next_event = self
                    .transport
                    .next_binary_event_for(Some(attachment_id.clone()))
                    .await?;
                match next_event {
                    Some(RemoteTransportEvent::Binary(frame)) => {
                        if frame.header.generation != accepted.generation {
                            return Err(BackendError::conflict(
                                "remote_file_generation_changed",
                                "the remote file changed while it was being transferred",
                            ));
                        }
                        receiver.push_binary_frame(&frame).map_err(|error| {
                            BackendError::failed(
                                "remote_file_transfer_invalid",
                                format!("{error:?}"),
                            )
                        })?;
                        if frame.header.end_of_stream {
                            break;
                        }
                    }
                    Some(RemoteTransportEvent::Closed) | None => {
                        return Err(BackendError::offline(
                            "remote_file_transfer_closed",
                            "the remote file transfer closed before completion",
                        ));
                    }
                    Some(_) => {}
                }
            }
            Ok(receiver.into_sink().bytes)
        }
        .await;
        let _ = self.transport.detach(attachment_id).await;
        result
    }

    pub fn connection_state(&self) -> crate::transport::RemoteConnectionSnapshot {
        self.transport.state()
    }

    /// Reads the Desktop's sidebar tree — folders, nesting, ordering, and the
    /// collapsed/pinned flags — so a compact client renders the layout the user
    /// arranged there instead of inventing its own.
    pub async fn sidebar_organization(
        &self,
    ) -> BackendResult<vibex_core::RemoteSidebarOrganizationSnapshot> {
        let payload = RemoteAgentRequest::GetSidebarOrganization(
            vibex_core::RemoteSidebarOrganizationRequest { auth: self.auth() },
        );
        let value = self
            .rpc(
                RemoteOperationKind::AgentSession,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
        Ok(decode::<vibex_core::RemoteSidebarOrganizationResponse>(value)?.snapshot)
    }

    /// Applies a sidebar change on the Desktop and returns the resulting tree.
    /// `expected_revision` is the snapshot the client rendered; the Desktop
    /// refuses the change when its own layout has moved on since.
    pub async fn mutate_sidebar_organization(
        &self,
        mut mutation: vibex_core::RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> BackendResult<vibex_core::RemoteSidebarOrganizationSnapshot> {
        inline_local_image_attachments_in_sidebar_mutation(self, &mut mutation).await;
        let payload = RemoteAgentRequest::MutateSidebarOrganization(
            vibex_core::RemoteSidebarOrganizationMutateRequest {
                auth: self.auth(),
                mutation,
                expected_revision,
            },
        );
        let value = self
            .rpc(
                RemoteOperationKind::AgentSession,
                payload,
                Some(vibex_core::RequestId::new()),
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
        Ok(decode::<vibex_core::RemoteSidebarOrganizationResponse>(value)?.snapshot)
    }

    pub fn capability_snapshot(&self) -> BackendCapabilitySnapshot {
        if let Some(info) = self.transport.server_info() {
            self.update_capabilities_from_server(&info);
        }
        let snapshot = self
            .capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if self.transport.state().state == RemoteConnectionState::Online {
            snapshot
        } else {
            let mut degraded = snapshot;
            for domain in [
                &mut degraded.agent,
                &mut degraded.workspace,
                &mut degraded.file,
                &mut degraded.git,
                &mut degraded.terminal,
                &mut degraded.office,
                &mut degraded.management,
                &mut degraded.device,
            ] {
                if domain.availability == vibex_backend::CapabilityAvailability::Available {
                    domain.availability = vibex_backend::CapabilityAvailability::Offline;
                }
            }
            degraded
        }
    }

    pub fn permits_remote_action(&self, action: RemoteActionClass) -> bool {
        self.transport.server_info().is_some_and(|info| {
            info.device_permissions.is_empty() || info.device_permissions.contains(&action)
        })
    }

    pub fn update_capabilities_from_server(&self, info: &vibex_core::RemoteServerInfoV2) {
        let mut capabilities = self
            .capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *capabilities = remote_capabilities(Some(info));
    }

    pub async fn connect(&self) -> BackendResult<vibex_core::RemoteServerInfoV2> {
        let info = self.transport.connect().await?;
        self.update_capabilities_from_server(&info);
        Ok(info)
    }

    /// Acquires a guard that keeps the transport open while an in-flight
    /// remote submission finishes delivering to the remote authority, even if
    /// the UI switches runtimes and triggers [`Self::disconnect`] before the
    /// multi-step RPC sequence completes.
    pub fn acquire_disconnect_guard(&self) -> RemoteDisconnectGuard {
        let mut state = self
            .disconnect_drain
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.active = state.active.saturating_add(1);
        drop(state);
        RemoteDisconnectGuard {
            state: Arc::clone(&self.disconnect_drain),
        }
    }

    pub fn has_active_disconnect_guards(&self) -> bool {
        self.disconnect_drain
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .active
            > 0
    }

    pub async fn disconnect(&self) -> BackendResult<()> {
        let waiter = {
            let mut state = self
                .disconnect_drain
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.active == 0 {
                None
            } else {
                let (tx, rx) = futures_channel::oneshot::channel();
                state.waiters.push(tx);
                Some(rx)
            }
        };
        if let Some(waiter) = waiter {
            #[cfg(not(target_family = "wasm"))]
            {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(90), waiter).await;
            }
            #[cfg(target_family = "wasm")]
            {
                let _ = waiter.await;
            }
        }
        self.transport.disconnect().await
    }

    pub fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal) {
        self.transport.apply_lifecycle_signal(signal);
    }

    /// Reads the same commit history endpoint used by the desktop Git rail.
    /// This stays an adapter method instead of expanding `GitBackend`, whose
    /// shared workflow intentionally covers only the compact mutation surface.
    pub async fn git_history(
        &self,
        request: GitHistoryRequest,
    ) -> BackendResult<GitHistoryResponse> {
        let workspace_id = request.workspace_id.clone();
        let payload = RemoteWorkbenchRequest::GitHistory(RemoteGitHistoryRequest {
            auth: self.auth(),
            request,
        });
        let value = self
            .rpc(
                RemoteOperationKind::Git,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
        let history = decode::<RemoteGitHistoryResponse>(value)?.history;
        if history.workspace_id != workspace_id {
            return Err(BackendError::failed(
                "remote_git_workspace_mismatch",
                "remote Git response workspace does not match the request",
            ));
        }
        Ok(history)
    }

    /// Reads the full detail of one commit (files and, optionally, the patch)
    /// through the same desktop Git endpoint. Like `git_history`, this stays an
    /// adapter method instead of expanding the compact `GitBackend` workflow.
    pub async fn git_commit_detail(
        &self,
        request: GitCommitDetailRequest,
    ) -> BackendResult<GitCommitDetail> {
        let workspace_id = request.workspace_id.clone();
        let payload = RemoteWorkbenchRequest::GitCommitDetail(RemoteGitCommitDetailRequest {
            auth: self.auth(),
            request,
        });
        let value = self
            .rpc(
                RemoteOperationKind::Git,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
        let detail = decode::<RemoteGitCommitDetailResponse>(value)?.detail;
        if detail.workspace_id != workspace_id {
            return Err(BackendError::failed(
                "remote_git_workspace_mismatch",
                "remote Git response workspace does not match the request",
            ));
        }
        Ok(detail)
    }

    /// Applies a destructive revert from the compact Git toolbar and returns
    /// the authoritative status snapshot produced by the desktop.
    pub async fn git_revert(
        &self,
        request: vibex_core::GitStageRequest,
    ) -> BackendResult<GitStatusSummary> {
        let request_id = vibex_core::RequestId::new();
        let idempotency_key = format!("mobile-git-revert:{}", request_id.as_str());
        let workspace_id = request.workspace_id.clone();
        let payload = RemoteWorkbenchRequest::GitRevert(RemoteGitStageRequest {
            auth: self.auth(),
            request,
        });
        let value = self
            .rpc(
                RemoteOperationKind::Git,
                payload,
                Some(request_id),
                Some((&idempotency_key, None, None)),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await?;
        let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
        if status.workspace_id != workspace_id {
            return Err(BackendError::failed(
                "remote_git_workspace_mismatch",
                "remote Git response workspace does not match the request",
            ));
        }
        Ok(status)
    }

    /// Runs fetch or push from the compact Git toolbar. The returned result
    /// may already include a fresh status, so callers can avoid a duplicate
    /// status round trip when it is present.
    pub async fn git_remote_action(
        &self,
        request: vibex_core::GitRemoteActionRequest,
    ) -> BackendResult<GitRemoteActionResult> {
        let request_id = vibex_core::RequestId::new();
        let idempotency_key = format!("mobile-git-remote:{}", request_id.as_str());
        let workspace_id = request.workspace_id.clone();
        let payload = RemoteWorkbenchRequest::GitRemoteAction(RemoteGitRemoteActionRequest {
            auth: self.auth(),
            request,
        });
        let value = self
            .rpc(
                RemoteOperationKind::Git,
                payload,
                Some(request_id),
                Some((&idempotency_key, None, None)),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await?;
        let result = decode::<RemoteGitRemoteActionResponse>(value)?.result;
        if result.workspace_id != workspace_id {
            return Err(BackendError::failed(
                "remote_git_workspace_mismatch",
                "remote Git response workspace does not match the request",
            ));
        }
        Ok(result)
    }

    pub async fn list_agent_config_summaries(
        &self,
        include_disabled: bool,
    ) -> BackendResult<Vec<vibex_core::RemoteAgentConfigSummary>> {
        let payload = RemoteProviderRequest::ListAgentSummaries(
            vibex_core::RemoteAgentConfigSummaryListRequest {
                auth: self.auth(),
                include_disabled,
            },
        );
        let value = self
            .rpc(
                RemoteOperationKind::ProviderSettings,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
        Ok(decode::<vibex_core::RemoteAgentConfigSummaryListResponse>(value)?.agents)
    }

    pub async fn resolve_unknown_mutation(
        &self,
        request_id: &vibex_core::RequestId,
    ) -> BackendResult<MessageSubmissionState> {
        // Reconnect never calls this automatically.  The caller first asks the
        // authoritative server whether the durable submission exists; only a
        // confirmed absence may lead to a deliberate retry with the same key.
        let query = self
            .unknown_mutation_queries
            .lock()
            .map_err(|_| {
                BackendError::failed(
                    "remote_mutation_query_registry_poisoned",
                    "remote mutation query registry is unavailable",
                )
            })?
            .get(request_id.as_str())
            .cloned()
            .ok_or_else(|| {
                BackendError::unsupported(
                    "remote_mutation_result_query_unavailable",
                    "this unknown mutation has no authoritative result-query operation",
                )
            })?;
        let UnknownMutationQuery::AgentMessage(request) = query;
        let payload =
            RemoteAgentRequest::GetMessageSubmission(RemoteAgentMessageSubmissionRequest {
                auth: self.auth(),
                request,
            });
        let value = self
            .rpc(
                RemoteOperationKind::AgentSession,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
        let submission = decode::<RemoteAgentMessageSubmissionResponse>(value)?.submission;
        if let Ok(mut queries) = self.unknown_mutation_queries.lock() {
            queries.remove(request_id.as_str());
        }
        self.transport.clear_unknown_mutation(request_id);
        Ok(submission)
    }

    async fn rpc_response<T: Serialize>(
        &self,
        operation: RemoteOperationKind,
        payload: T,
        request_id: Option<vibex_core::RequestId>,
        mutation: Option<(&str, Option<&str>, Option<u64>)>,
        timeout_class: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<vibex_core::RemoteRpcResponseV2> {
        let payload = serde_json::to_value(payload).map_err(|_| {
            BackendError::failed(
                "remote_payload_encode_failed",
                "remote request payload could not be encoded",
            )
        })?;
        let mut request = vibex_core::RemoteRpcRequestV2::new(operation, Some(payload));
        if let Some(request_id) = request_id {
            request.request_id = request_id;
        }
        request.timeout_class = timeout_class;
        if let Some((key, revision, generation)) = mutation {
            request.mutation = Some(vibex_core::RemoteMutationContract {
                idempotency_key: key.to_string(),
                expected_revision: revision.map(str::to_string),
                expected_generation: generation,
            });
        }
        #[cfg(not(target_family = "wasm"))]
        let response = {
            let priority = if request.is_priority() {
                RemoteRpcPriority::Critical
            } else {
                RemoteRpcPriority::Normal
            };
            let mut attempt = 0_u32;
            loop {
                let permit = self.rpc_gate.acquire(priority).await.ok_or_else(|| {
                    BackendError::offline(
                        "remote_rpc_client_closed",
                        "remote RPC concurrency gate is closed",
                    )
                })?;
                let result = self.transport.request(request.clone()).await;
                drop(permit);
                match result {
                    Ok(response) => break response,
                    Err(error)
                        if error.code == "remote_rpc_concurrency_limit"
                            && attempt < REMOTE_RPC_CONCURRENCY_RETRY_ATTEMPTS =>
                    {
                        use rand_core::RngCore as _;
                        let delay = concurrency_retry_delay(attempt, rand_core::OsRng.next_u32());
                        attempt += 1;
                        tokio::time::sleep(delay).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        #[cfg(target_family = "wasm")]
        let response = self.transport.request(request).await?;
        if let Some(error) = response.error {
            return Err(BackendError::from(error.error));
        }
        Ok(response)
    }

    async fn rpc<T: Serialize>(
        &self,
        operation: RemoteOperationKind,
        payload: T,
        request_id: Option<vibex_core::RequestId>,
        mutation: Option<(&str, Option<&str>, Option<u64>)>,
        timeout_class: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<serde_json::Value> {
        let response = self
            .rpc_response(operation, payload, request_id, mutation, timeout_class)
            .await?;
        response.payload.ok_or_else(|| {
            BackendError::failed(
                "remote_payload_missing",
                "remote response did not contain a typed payload",
            )
        })
    }

    fn auth(&self) -> RemoteAuthProof {
        self.auth.clone()
    }

    fn mutation_key<T>(request: &MutationRequest<T>) -> String {
        request
            .idempotency_key
            .clone()
            .unwrap_or_else(|| format!("remote-client:{}", request.request_id.as_str()))
    }

    fn remember_unknown_query(
        &self,
        request_id: &vibex_core::RequestId,
        query: UnknownMutationQuery,
    ) {
        if let Ok(mut queries) = self.unknown_mutation_queries.lock() {
            queries.insert(request_id.as_str().to_string(), query);
        }
    }

    fn clear_unknown_query(&self, request_id: &vibex_core::RequestId) {
        if let Ok(mut queries) = self.unknown_mutation_queries.lock() {
            queries.remove(request_id.as_str());
        }
        self.transport.clear_unknown_mutation(request_id);
    }

    fn unsupported<T>(&self, code: &'static str, message: &'static str) -> BackendFuture<'_, T> {
        Box::pin(async move { Err(BackendError::unsupported(code, message)) })
    }
}

impl WebRemoteBackend {
    pub fn facade(self: &Arc<Self>) -> BackendFacade {
        let _ = self.capability_snapshot();
        BackendFacade::new_shared(
            self.capabilities.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
            self.clone(),
        )
        .with_bot(self.clone())
        .with_forge(self.clone())
        .with_plugin(self.clone())
        .with_phone(self.clone())
        .with_computer(self.clone())
        .with_office(self.clone())
        .with_pdf(self.clone())
        .with_data(self.clone())
        .with_archive(self.clone())
        .with_media(self.clone())
    }
}

struct RemoteEventSubscription {
    transport: Arc<dyn RemoteTransport>,
    /// Set only for the consumer of the catalogue mirror, whose next sync a
    /// held `sidebar` event would not change. Every other subscriber sees
    /// every `sidebar` event.
    session_catalog: Option<Arc<crate::SessionCatalogMirror>>,
}

/// Whether `event` is a `sidebar` event announcing a catalogue revision the
/// mirror already holds: the read that would follow it would return nothing.
fn sidebar_event_is_held(
    event: &RemoteInboundEvent,
    catalog: &crate::SessionCatalogMirror,
) -> bool {
    event.event.channel == "sidebar"
        && event
            .event
            .payload
            .as_ref()
            .and_then(|payload| {
                serde_json::from_value::<vibex_core::RemoteSidebarEventPayload>(payload.clone())
                    .ok()
            })
            .is_some_and(|payload| catalog.holds(&payload))
}

impl BackendEventSubscription for RemoteEventSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<BackendEvent>> {
        let transport = self.transport.clone();
        let session_catalog = self.session_catalog.clone();
        Box::pin(async move {
            loop {
                match transport.next_domain_event().await? {
                    Some(RemoteTransportEvent::Event(event)) => match event.decision {
                        SyncDecision::Apply => {
                            if session_catalog
                                .as_deref()
                                .is_some_and(|catalog| sidebar_event_is_held(&event, catalog))
                            {
                                continue;
                            }
                            return Ok(Some(map_remote_event(event)));
                        }
                        SyncDecision::IgnoreDuplicate | SyncDecision::IgnoreStaleGeneration => {
                            // The transport has already advanced/deduplicated
                            // the authoritative cursor.  Never expose a replay
                            // as a second UI event.
                        }
                        SyncDecision::CatchUp {
                            domain, generation, ..
                        }
                        | SyncDecision::Resync {
                            domain, generation, ..
                        } => {
                            transport.acknowledge_domain_resync(
                                &domain,
                                generation,
                                event.event.sequence,
                            );
                            if let Some(projection) = projection_for_domain(&domain) {
                                return Ok(Some(BackendEvent::ProjectionInvalidated(projection)));
                            }
                            return Ok(Some(name_relay_behind_session(
                                lagged_for_domain(&domain, 0, true),
                                &event.event,
                            )));
                        }
                    },
                    Some(RemoteTransportEvent::Control(
                        vibex_core::RemoteControlMessageV2::ResyncRequired(resync),
                    )) => return Ok(Some(lagged_for_domain(&resync.domain, 0, false))),
                    Some(RemoteTransportEvent::Closed)
                    | Some(RemoteTransportEvent::Control(
                        vibex_core::RemoteControlMessageV2::Close(_),
                    ))
                    | None => {
                        if matches!(
                            transport.state().state,
                            crate::transport::RemoteConnectionState::Revoked
                                | crate::transport::RemoteConnectionState::Incompatible
                        ) {
                            return Ok(None);
                        }
                        return Ok(Some(BackendEvent::Disconnected));
                    }
                    Some(RemoteTransportEvent::Binary(_))
                    | Some(RemoteTransportEvent::Control(_)) => {
                        // Binary terminal/file frames are consumed by their
                        // dedicated subscriptions; unrelated controls must
                        // not make the domain event stream look exhausted.
                    }
                }
            }
        })
    }
}

/// Names the session a Relay `relayBehind` marker stands for, so the refetch
/// that answers the lag can start with that session's timeline. Any other
/// event leaves the lag as it was.
fn name_relay_behind_session(
    lagged: BackendEvent,
    event: &vibex_core::RemoteEventV2,
) -> BackendEvent {
    let BackendEvent::Lagged {
        stream,
        skipped,
        mut refetch,
        observed_live,
    } = lagged
    else {
        return lagged;
    };
    if event.channel == "agent_session"
        && let Some(behind) = vibex_core::RemoteRelayBehindV1::from_payload(event.payload.as_ref())
    {
        refetch.session_id = behind.session_id;
        return BackendEvent::Lagged {
            stream,
            skipped: skipped.max(behind.skipped_events),
            refetch,
            observed_live,
        };
    }
    BackendEvent::Lagged {
        stream,
        skipped,
        refetch,
        observed_live,
    }
}

fn map_remote_event(event: RemoteInboundEvent) -> BackendEvent {
    if vibex_core::RemoteRelayBehindV1::from_payload(event.event.payload.as_ref()).is_some() {
        let lagged = lagged_for_domain(&event.event.channel, 0, true);
        return name_relay_behind_session(lagged, &event.event);
    }
    let channel = event.event.channel.as_str();
    if let Some(payload) = event.event.payload {
        if channel == "agent_session"
            && let Ok(timeline) = serde_json::from_value::<TimelineLiveEvent>(payload.clone())
        {
            return BackendEvent::Timeline(timeline);
        }
        if channel == "agent_notification"
            && let Ok(notification) =
                serde_json::from_value::<AgentNotificationIntent>(payload.clone())
        {
            return BackendEvent::Notification(notification);
        }
        if channel == "runtime"
            && let Ok(runtime) =
                serde_json::from_value::<vibex_core::RuntimeSessionEvent>(payload.clone())
        {
            return BackendEvent::Runtime(runtime);
        }
        // An identity change rides the device channel with the new name in the
        // payload, so a connected client applies the rename without
        // reconnecting or refetching a projection.
        if channel == "device"
            && let Ok(renamed) =
                serde_json::from_value::<vibex_core::RemoteRuntimeRenamed>(payload.clone())
        {
            return BackendEvent::RuntimeRenamed(renamed);
        }
        if channel == "device"
            && let Ok(renamed) =
                serde_json::from_value::<vibex_core::RemoteDeviceRenamed>(payload.clone())
        {
            return BackendEvent::DeviceRenamed(renamed);
        }
        if channel == "agent_quota"
            && let Ok(quota) =
                serde_json::from_value::<vibex_core::AgentSubscriptionQuota>(payload.clone())
        {
            return BackendEvent::AgentQuotaUpdated(Box::new(quota));
        }
        if channel == "agent_quota_notice"
            && let Ok(notice) =
                serde_json::from_value::<vibex_core::AgentQuotaLimitNotice>(payload.clone())
        {
            return BackendEvent::AgentQuotaLimitNotice(notice);
        }
        if channel == "provider"
            && let Ok(plugin_event) =
                serde_json::from_value::<vibex_core::RemotePluginChangedEvent>(payload.clone())
        {
            return BackendEvent::PluginsChanged(plugin_event);
        }
    }
    if let Some(projection) = projection_for_domain(channel) {
        return BackendEvent::ProjectionInvalidated(projection);
    }
    BackendEvent::Lagged {
        stream: stream_for_domain(channel),
        skipped: 0,
        refetch: refetch_for_domain(channel),
        observed_live: true,
    }
}

fn lagged_for_domain(domain: &str, skipped: u64, observed_live: bool) -> BackendEvent {
    BackendEvent::Lagged {
        stream: stream_for_domain(domain),
        skipped,
        refetch: refetch_for_domain(domain),
        observed_live,
    }
}

fn projection_for_domain(domain: &str) -> Option<vibex_backend::BackendProjection> {
    use vibex_backend::BackendProjection;
    match domain {
        "file" => Some(BackendProjection::Files),
        "git" => Some(BackendProjection::Git),
        "sidebar" => Some(BackendProjection::Sidebar),
        "provider" | "device" | "scheduled" | "automation" => Some(BackendProjection::Management),
        _ => None,
    }
}

fn stream_for_domain(domain: &str) -> BackendEventStream {
    match domain {
        "agent_session" => BackendEventStream::Timeline,
        "runtime" => BackendEventStream::Runtime,
        _ => BackendEventStream::Fanout,
    }
}

fn refetch_for_domain(domain: &str) -> BackendRefetch {
    BackendRefetch {
        session_id: None,
        timeline: domain == "agent_session",
        runtime: domain == "runtime",
        runtime_selection: domain == "runtime",
        projection: projection_for_domain(domain),
    }
}

impl AgentBackend for WebRemoteBackend {
    fn team_snapshot(
        &self,
        request: vibex_core::TeamSnapshotRequest,
    ) -> BackendFuture<'_, vibex_core::TeamSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetTeamSnapshot(vibex_core::RemoteTeamReadRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::TeamSnapshot>(value)
        })
    }

    fn session_tree(
        &self,
        request: vibex_core::SessionTreeRequest,
    ) -> BackendFuture<'_, vibex_core::SessionTreePage> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetSessionTree(vibex_core::RemoteTeamReadRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::SessionTreePage>(value)
        })
    }

    fn send_message_with_mentions(
        &self,
        request: MutationRequest<vibex_core::HumanAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<vibex_core::TimelineItem>> {
        let supports_mentions = self
            .capability_snapshot()
            .agent
            .supports(BackendOperation::AgentSendMessageWithMentions);
        if !supports_mentions {
            if request.payload.mentions.is_empty() {
                return self.send_message(MutationRequest {
                    request_id: request.request_id,
                    idempotency_key: request.idempotency_key,
                    expected_revision: request.expected_revision,
                    payload: request.payload.message,
                });
            }
            return Box::pin(async {
                Err(BackendError::unsupported(
                    "agent_team_unavailable",
                    "Selected references are unavailable on this backend",
                ))
            });
        }
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let request_id = request.request_id.clone();
            let mut request_payload = request.payload;
            inline_local_image_attachments(&mut request_payload.message.attachments).await;
            this.stage_local_non_inlined_attachments(&mut request_payload.message.attachments)
                .await;
            let query = GetMessageSubmissionRequest {
                session_id: request_payload.message.session_id.clone(),
                message_idempotency_key: request_payload.message.message_idempotency_key.clone(),
            };
            let payload = RemoteAgentRequest::SendMessageWithMentions(
                vibex_core::RemoteTeamMutationRequest {
                    auth: this.auth(),
                    request: request_payload,
                    idempotency_key: key.clone(),
                },
            );
            this.remember_unknown_query(&request_id, UnknownMutationQuery::AgentMessage(query));
            let value = match this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await
            {
                Ok(value) => value,
                Err(error) => {
                    if !is_unknown_mutation_error(&error) {
                        this.clear_unknown_query(&request_id);
                    }
                    return Err(error);
                }
            };
            this.clear_unknown_query(&request_id);
            decode::<Vec<vibex_core::TimelineItem>>(value)
        })
    }

    fn set_session_access(
        &self,
        request: MutationRequest<vibex_core::SessionAccessRequest>,
    ) -> BackendFuture<'_, vibex_core::SessionAccessResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::SetSessionAccess(vibex_core::RemoteTeamMutationRequest {
                    auth: this.auth(),
                    request: request.payload,
                    idempotency_key: key.clone(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::SessionAccessResult>(value)
        })
    }

    fn control_goal(
        &self,
        request: MutationRequest<vibex_core::AgentGoalControlRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentGoalControlResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::ControlGoal(vibex_core::RemoteTeamMutationRequest {
                auth: this.auth(),
                request: request.payload,
                idempotency_key: key.clone(),
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::AgentGoalControlResult>(value)
        })
    }

    fn delegate_session(
        &self,
        request: MutationRequest<vibex_core::HumanDelegationRequest>,
    ) -> BackendFuture<'_, vibex_core::HumanDelegationResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::DelegateSession(vibex_core::RemoteTeamMutationRequest {
                    auth: this.auth(),
                    request: request.payload,
                    idempotency_key: key.clone(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::HumanDelegationResult>(value)
        })
    }

    fn control_team_task(
        &self,
        request: MutationRequest<vibex_core::TeamTaskControlRequest>,
    ) -> BackendFuture<'_, vibex_core::DelegationTaskView> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::ControlTeamTask(vibex_core::RemoteTeamMutationRequest {
                    auth: this.auth(),
                    request: request.payload,
                    idempotency_key: key.clone(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::DelegationTaskView>(value)
        })
    }

    fn present_team(
        &self,
        request: MutationRequest<vibex_core::TeamPresentationRequest>,
    ) -> BackendFuture<'_, vibex_core::PresentationOutcome> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::PresentTeam(vibex_core::RemoteTeamMutationRequest {
                auth: this.auth(),
                request: request.payload,
                idempotency_key: key.clone(),
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::PresentationOutcome>(value)
        })
    }

    fn acknowledge_team_events(
        &self,
        request: MutationRequest<vibex_core::TeamAcknowledgeRequest>,
    ) -> BackendFuture<'_, usize> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::AcknowledgeTeamEvents(vibex_core::RemoteTeamMutationRequest {
                    auth: this.auth(),
                    request: request.payload,
                    idempotency_key: key.clone(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<usize>(value)
        })
    }

    fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
        Ok(Box::new(RemoteEventSubscription {
            transport: self.transport.clone(),
            session_catalog: None,
        }))
    }

    fn subscribe_session_catalog_consumer(
        &self,
    ) -> BackendResult<Box<dyn BackendEventSubscription>> {
        Ok(Box::new(RemoteEventSubscription {
            transport: self.transport.clone(),
            session_catalog: Some(self.session_catalog.clone()),
        }))
    }

    fn list_sessions(&self, include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ListSessions(RemoteAgentSessionListRequest {
                auth: this.auth(),
                include_archived: Some(include_archived),
                // The facade returns session metadata. Bundling a preview for
                // every session can exceed the WebSocket frame budget, and
                // timeline reads already have their own paginated operation.
                timeline_limit: Some(0),
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let response: RemoteAgentSessionListResponse = decode(value)?;
            Ok(response
                .sessions
                .into_iter()
                .map(|summary| summary.session)
                .collect())
        })
    }

    fn sync_session_catalog(&self, force_full: bool) -> BackendFuture<'_, SessionCatalogSync> {
        let this = self.clone();
        Box::pin(async move {
            // An older runtime rejects the request it does not know, so it
            // keeps answering the whole list.
            if !this.supports_catalog_delta() {
                return Ok(SessionCatalogSync::full(this.list_sessions(false).await?));
            }
            let (mut catalog_epoch, mut since_revision) = if force_full {
                (None, None)
            } else {
                this.session_catalog.cursor()
            };
            loop {
                let whole = since_revision.is_none();
                let payload = RemoteAgentRequest::ListSessionsSince(
                    vibex_core::RemoteAgentSessionsSinceRequest {
                        auth: this.auth(),
                        catalog_epoch,
                        since_revision,
                    },
                );
                let value = this
                    .rpc(
                        RemoteOperationKind::AgentSession,
                        payload,
                        None,
                        None,
                        vibex_core::RemoteTimeoutClass::Standard,
                    )
                    .await?;
                let response: vibex_core::RemoteAgentSessionsSinceResponse = decode(value)?;
                if let Some(sync) = this.session_catalog.apply(response) {
                    return Ok(sync);
                }
                // The mirror was reset or moved to another epoch while the
                // delta was on the wire; it cannot be patched, so read it whole.
                if whole {
                    return Err(BackendError::failed(
                        "remote_session_catalog_unapplied",
                        "the runtime answered a whole-catalogue read with a delta",
                    ));
                }
                (catalog_epoch, since_revision) = (None, None);
            }
        })
    }

    fn commit_session_catalog(&self, token: u64) {
        self.session_catalog.commit(token);
    }

    fn reset_session_catalog(&self) {
        self.session_catalog.reset();
    }

    fn committed_session_catalog(&self) -> Option<vibex_backend::SessionCatalogSnapshot> {
        self.session_catalog.committed_snapshot()
    }

    fn seed_session_catalog(&self, snapshot: vibex_backend::SessionCatalogSnapshot) {
        self.session_catalog.seed(snapshot);
    }

    fn session_catalog_delta(&self) -> bool {
        self.supports_catalog_delta()
    }

    fn open_session(&self, session_id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetSession(RemoteAgentSessionDetailRequest {
                auth: this.auth(),
                session_id,
                timeline_limit: Some(0),
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentSessionDetailResponse>(value)?.session)
        })
    }

    fn create_session(
        &self,
        request: MutationRequest<CreateAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::CreateSession(RemoteAgentCreateSessionRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentCreateSessionResponse>(value)?.session)
        })
    }

    fn create_terminal_session(
        &self,
        request: MutationRequest<vibex_core::CreateTerminalSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::CreateTerminalSession(
                RemoteAgentCreateTerminalSessionRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentCreateTerminalSessionResponse>(value)?.session)
        })
    }

    fn restart_terminal_session(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::RestartTerminalSession(RemoteAgentSessionActionRequest {
                    auth: this.auth(),
                    session_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentRestartTerminalSessionResponse>(value)?.session)
        })
    }

    fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::FetchTimeline(RemoteAgentTimelineFetchRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentTimelineFetchResponse>(value)?.page)
        })
    }

    fn fetch_timeline_item(
        &self,
        request: vibex_core::FetchTimelineItemRequest,
    ) -> BackendFuture<'_, vibex_core::TimelineItem> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::FetchTimelineItem(RemoteAgentTimelineItemFetchRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentTimelineItemFetchResponse>(value)?.item)
        })
    }

    fn fetch_turn_index(
        &self,
        request: vibex_core::FetchTurnIndexRequest,
    ) -> BackendFuture<'_, vibex_core::TimelineTurnIndex> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::FetchTurnIndex(RemoteAgentTurnIndexFetchRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentTurnIndexFetchResponse>(value)?.index)
        })
    }

    fn get_timeline_display_settings(&self) -> BackendFuture<'_, AgentTimelineDisplaySettings> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetTimelineDisplaySettings(
                RemoteAgentTimelineDisplaySettingsRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentTimelineDisplaySettingsResponse>(value)?.settings)
        })
    }

    fn set_timeline_display_settings(
        &self,
        request: MutationRequest<AgentTimelineDisplaySettings>,
    ) -> BackendFuture<'_, AgentTimelineDisplaySettings> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::SetTimelineDisplaySettings(
                vibex_core::RemoteAgentSetTimelineDisplaySettingsRequest {
                    auth: this.auth(),
                    settings: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentTimelineDisplaySettingsResponse>(value)?.settings)
        })
    }

    fn get_composer_draft(&self, session_id: VibexSessionId) -> BackendFuture<'_, Option<String>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetComposerDraft(RemoteAgentComposerDraftRequest {
                auth: this.auth(),
                session_id,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentComposerDraftResponse>(value)?.draft)
        })
    }

    fn set_composer_draft(
        &self,
        session_id: VibexSessionId,
        draft: Option<String>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::SetComposerDraft(
                vibex_core::RemoteAgentSetComposerDraftRequest {
                    auth: this.auth(),
                    session_id,
                    draft,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<RemoteAgentComposerDraftResponse>(value)?;
            Ok(())
        })
    }

    fn agent_tool_preferences(&self) -> BackendFuture<'_, vibex_core::AgentToolPreferences> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetAgentToolPreferences(
                vibex_core::RemoteAgentToolPreferencesRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentToolPreferencesResponse>(value)?.preferences)
        })
    }

    fn set_agent_tool_enabled(
        &self,
        request: MutationRequest<vibex_core::AgentToolPreferenceUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentToolPreferences> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::SetAgentToolEnabled(
                vibex_core::RemoteAgentToolPreferenceUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentToolPreferencesResponse>(value)?.preferences)
        })
    }

    fn scan_local_history(&self) -> BackendFuture<'_, vibex_core::LocalHistoryScanResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ScanLocalHistory(
                vibex_core::RemoteAgentScanLocalHistoryRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentScanLocalHistoryResponse>(value)?.result)
        })
    }

    fn import_local_history(
        &self,
        request: MutationRequest<Vec<vibex_core::LocalHistorySelection>>,
    ) -> BackendFuture<'_, vibex_core::LocalHistoryImportResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::ImportLocalHistory(
                vibex_core::RemoteAgentImportLocalHistoryRequest {
                    auth: this.auth(),
                    selections: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentImportLocalHistoryResponse>(value)?.result)
        })
    }

    fn fork_session(
        &self,
        request: MutationRequest<ForkAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::ForkSession(RemoteAgentForkSessionRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentForkSessionResponse>(value)?.session)
        })
    }

    fn export_session_clone_bundle(
        &self,
        mut request: vibex_core::SessionCloneExportRequest,
    ) -> BackendFuture<'_, vibex_core::SessionCloneBundle> {
        let this = self.clone();
        Box::pin(async move {
            if request.max_inline_artifact_bytes.is_none() {
                request.max_inline_artifact_bytes =
                    Some(vibex_core::SESSION_CLONE_INLINE_ARTIFACT_MAX_BYTES);
            }
            let payload = RemoteAgentRequest::ExportSessionCloneBundle(
                RemoteAgentExportSessionCloneBundleRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let mut bundle = decode::<RemoteAgentExportSessionCloneBundleResponse>(value)?.bundle;

            let max_staged_bytes = vibex_core::MAX_NATIVE_ARTIFACT_BYTES_PER_SESSION + 512 * 1024;
            for session in &mut bundle.sessions {
                let Some(vibex_core::NativeSessionCloneArtifact::StagedRef {
                    transfer_id,
                    total_bytes,
                    total_chunks,
                }) = session.native_artifact.clone()
                else {
                    continue;
                };
                if total_chunks == 0 || total_chunks > vibex_core::MAX_SESSION_CLONE_ARTIFACT_CHUNKS
                {
                    return Err(BackendError::failed(
                        "session_clone_chunk_count_invalid",
                        "Remote server returned an out-of-range staged artifact chunk count",
                    ));
                }
                let mut assembled = Vec::with_capacity(total_bytes.min(max_staged_bytes));
                for chunk_index in 0..total_chunks {
                    let chunk_payload = RemoteAgentRequest::DownloadSessionCloneArtifactChunk(
                        RemoteAgentDownloadSessionCloneArtifactChunkRequest {
                            auth: this.auth(),
                            request: vibex_core::SessionCloneDownloadArtifactChunkRequest {
                                transfer_id: transfer_id.clone(),
                                chunk_index,
                            },
                        },
                    );
                    let chunk_value = this
                        .rpc(
                            RemoteOperationKind::AgentSession,
                            chunk_payload,
                            None,
                            None,
                            vibex_core::RemoteTimeoutClass::LongRunning,
                        )
                        .await?;
                    let chunk_resp =
                        decode::<RemoteAgentDownloadSessionCloneArtifactChunkResponse>(
                            chunk_value,
                        )?
                        .response;
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(chunk_resp.data_base64.trim())
                        .map_err(|_| {
                            BackendError::failed(
                                "session_clone_chunk_base64_invalid",
                                "Failed to decode downloaded session clone artifact chunk",
                            )
                        })?;
                    if assembled.len().saturating_add(decoded.len()) > max_staged_bytes {
                        return Err(BackendError::failed(
                            "session_clone_native_artifact_too_large",
                            "Downloaded native session clone artifact exceeded safety limit",
                        ));
                    }
                    assembled.extend_from_slice(&decoded);
                }
                let artifact: vibex_core::NativeSessionCloneArtifact =
                    serde_json::from_slice(&assembled).map_err(|_| {
                        BackendError::failed(
                            "session_clone_staged_artifact_invalid",
                            "Failed to decode reassembled native session clone artifact",
                        )
                    })?;
                session.native_artifact = Some(artifact);
            }

            Ok(bundle)
        })
    }

    fn import_session_clone_bundle(
        &self,
        request: MutationRequest<vibex_core::SessionCloneImportRequest>,
    ) -> BackendFuture<'_, vibex_core::SessionCloneImportResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let mut import_request = request.payload;

            let mut server_supports_chunk_upload = true;
            for entry in &mut import_request.sessions {
                if !server_supports_chunk_upload {
                    break;
                }
                let should_stage = entry.session.native_artifact.as_ref().is_some_and(|a| {
                    !matches!(a, vibex_core::NativeSessionCloneArtifact::StagedRef { .. })
                        && a.approx_byte_len() > vibex_core::SESSION_CLONE_INLINE_ARTIFACT_MAX_BYTES
                });
                if !should_stage {
                    continue;
                }
                let Some(artifact) = entry.session.native_artifact.as_ref() else {
                    continue;
                };
                let encoded = serde_json::to_vec(artifact).map_err(|_| {
                    BackendError::failed(
                        "session_clone_stage_serialize_failed",
                        "Failed to serialize native session clone artifact for chunked upload",
                    )
                })?;
                let chunks: Vec<&[u8]> = encoded
                    .chunks(vibex_core::SESSION_CLONE_ARTIFACT_CHUNK_BYTES)
                    .collect();
                let total_chunks = u32::try_from(chunks.len()).map_err(|_| {
                    BackendError::failed(
                        "session_clone_chunk_count_invalid",
                        "Native session clone artifact requires too many chunks",
                    )
                })?;
                let transfer_id = vibex_core::new_session_clone_transfer_id();

                let mut staged_ok = true;
                for (index, chunk_bytes) in chunks.into_iter().enumerate() {
                    let chunk_index = index as u32;
                    let data_base64 = base64::engine::general_purpose::STANDARD.encode(chunk_bytes);
                    let chunk_payload = RemoteAgentRequest::UploadSessionCloneArtifactChunk(
                        RemoteAgentUploadSessionCloneArtifactChunkRequest {
                            auth: this.auth(),
                            request: vibex_core::SessionCloneUploadArtifactChunkRequest {
                                transfer_id: transfer_id.clone(),
                                chunk_index,
                                total_chunks,
                                data_base64,
                            },
                        },
                    );
                    match this
                        .rpc(
                            RemoteOperationKind::AgentSession,
                            chunk_payload,
                            None,
                            None,
                            vibex_core::RemoteTimeoutClass::LongRunning,
                        )
                        .await
                    {
                        Ok(value) => {
                            let _ = decode::<RemoteAgentUploadSessionCloneArtifactChunkResponse>(
                                value,
                            )?;
                        }
                        Err(error)
                            if chunk_index == 0
                                && error
                                    .message
                                    .contains("upload_session_clone_artifact_chunk") =>
                        {
                            // Older remote runtime does not implement chunked artifact staging;
                            // fall back to inline delivery (works on LAN or small artifacts).
                            server_supports_chunk_upload = false;
                            staged_ok = false;
                            break;
                        }
                        Err(error) => return Err(error),
                    }
                }

                if staged_ok {
                    entry.session.native_artifact =
                        Some(vibex_core::NativeSessionCloneArtifact::StagedRef {
                            transfer_id,
                            total_bytes: encoded.len(),
                            total_chunks,
                        });
                }
            }

            let payload = RemoteAgentRequest::ImportSessionCloneBundle(
                RemoteAgentImportSessionCloneBundleRequest {
                    auth: this.auth(),
                    request: import_request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentImportSessionCloneBundleResponse>(value)?.result)
        })
    }

    fn resolve_opaque_locator(
        &self,
        notification_id: String,
        opaque_locator: String,
    ) -> BackendFuture<'_, RemoteDeepLinkResolution> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::ResolveOpaqueLocator(RemoteAgentDeepLinkResolveRequest {
                    auth: this.auth(),
                    notification_id,
                    opaque_locator,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentDeepLinkResolveResponse>(value)?.resolution)
        })
    }

    fn send_message(
        &self,
        request: MutationRequest<SendAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let request_id = request.request_id.clone();
            let mut request_payload = request.payload;
            inline_local_image_attachments(&mut request_payload.attachments).await;
            this.stage_local_non_inlined_attachments(&mut request_payload.attachments)
                .await;
            let query = GetMessageSubmissionRequest {
                session_id: request_payload.session_id.clone(),
                message_idempotency_key: request_payload.message_idempotency_key.clone(),
            };
            let payload = RemoteAgentRequest::SendMessage(RemoteAgentSendMessageRequest {
                auth: this.auth(),
                request: request_payload,
            });
            this.remember_unknown_query(&request_id, UnknownMutationQuery::AgentMessage(query));
            let value = match this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await
            {
                Ok(value) => value,
                Err(error) => {
                    if !is_unknown_mutation_error(&error) {
                        this.clear_unknown_query(&request_id);
                    }
                    return Err(error);
                }
            };
            this.clear_unknown_query(&request_id);
            Ok(decode::<RemoteAgentSendMessageResponse>(value)?.appended_items)
        })
    }

    fn continue_turn(
        &self,
        request: MutationRequest<ContinueAgentTurnRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::ContinueTurn(vibex_core::RemoteAgentContinueTurnRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentContinueTurnResponse>(value)?.appended_items)
        })
    }

    fn interrupt(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::Interrupt(RemoteAgentInterruptRequest {
                auth: this.auth(),
                session_id: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentInterruptResponse>(value)?.interrupted)
        })
    }

    fn native_steering_supported(&self, session_id: VibexSessionId) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::NativeSteeringSupported(
                RemoteAgentNativeSteeringSupportedRequest {
                    auth: this.auth(),
                    session_id,
                },
            );
            let value = match this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await
            {
                Ok(value) => value,
                Err(error) if error.code == "remote_agent_payload_invalid" => return Ok(false),
                Err(error) => return Err(error),
            };
            Ok(decode::<RemoteAgentNativeSteeringSupportedResponse>(value)?.supported)
        })
    }

    fn steer_message(
        &self,
        request: MutationRequest<vibex_core::SteerAgentMessageRequest>,
    ) -> BackendFuture<'_, vibex_core::SteerAgentMessageResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let mut request_payload = request.payload;
            inline_local_image_attachments(&mut request_payload.attachments).await;
            this.stage_local_non_inlined_attachments(&mut request_payload.attachments)
                .await;
            let payload = RemoteAgentRequest::SteerMessage(RemoteAgentSteerMessageRequest {
                auth: this.auth(),
                request: request_payload,
            });
            let value = match this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await
            {
                Ok(value) => value,
                Err(error) if error.code == "remote_agent_payload_invalid" => {
                    return Err(BackendError::unsupported(
                        "agent_steering_unavailable",
                        "Remote runtime does not support native Agent steering",
                    ));
                }
                Err(error) => return Err(error),
            };
            Ok(decode::<RemoteAgentSteerMessageResponse>(value)?.result)
        })
    }

    fn resolve_permission(
        &self,
        request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::ResolvePermission(RemoteAgentResolvePermissionRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentResolvePermissionResponse>(value)?.item)
        })
    }

    fn resolve_elicitation(
        &self,
        request: MutationRequest<ResolveElicitationRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::ResolveElicitation(RemoteAgentResolveElicitationRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentResolveElicitationResponse>(value)?.item)
        })
    }

    fn submit_ui_surface(
        &self,
        request: MutationRequest<SubmitUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::SubmitUiSurface(RemoteAgentSubmitUiSurfaceRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentSubmitUiSurfaceResponse>(value)?.item)
        })
    }

    fn dismiss_ui_surface(
        &self,
        request: MutationRequest<DismissUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::DismissUiSurface(RemoteAgentDismissUiSurfaceRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentDismissUiSurfaceResponse>(value)?.item)
        })
    }

    fn read_ui_surface_html(
        &self,
        request: ReadUiSurfaceHtmlRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceHtmlResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::ReadUiSurfaceHtml(RemoteAgentReadUiSurfaceHtmlRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentReadUiSurfaceHtmlResponse>(value)?.response)
        })
    }

    fn read_ui_surface_snapshot(
        &self,
        request: ReadUiSurfaceSnapshotRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceSnapshotResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ReadUiSurfaceSnapshot(
                RemoteAgentReadUiSurfaceSnapshotRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentReadUiSurfaceSnapshotResponse>(value)?.response)
        })
    }

    fn set_ui_surface_pinned(
        &self,
        request: MutationRequest<SetUiSurfacePinnedRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::SetUiSurfacePinned(RemoteAgentSetUiSurfacePinnedRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentSetUiSurfacePinnedResponse>(value)?.item)
        })
    }

    fn proxy_mcp_app_bridge(
        &self,
        request: McpAppBridgeRequest,
    ) -> BackendFuture<'_, McpAppBridgeResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::ProxyMcpAppBridge(RemoteAgentProxyMcpAppBridgeRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentProxyMcpAppBridgeResponse>(value)?.response)
        })
    }

    fn replace_user_message(
        &self,
        request: MutationRequest<ReplaceUserMessagePayload>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let mut request_payload = request.payload;
            inline_local_image_attachments(&mut request_payload.message.attachments).await;
            this.stage_local_non_inlined_attachments(&mut request_payload.message.attachments)
                .await;
            let payload =
                RemoteAgentRequest::ReplaceUserMessage(RemoteAgentReplaceUserMessageRequest {
                    auth: this.auth(),
                    payload: request_payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentReplaceUserMessageResponse>(value)?.items)
        })
    }

    fn rename_session(
        &self,
        request: MutationRequest<RenameAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::RenameSession(RemoteAgentRenameSessionRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentRenameSessionResponse>(value)?.session)
        })
    }

    fn archive_session(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::ArchiveSession(RemoteAgentSessionActionRequest {
                auth: this.auth(),
                session_id: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let response = decode::<RemoteAgentSessionActionResponse>(value)?;
            if response.completed {
                Ok(())
            } else {
                Err(BackendError::failed(
                    "remote_agent_session_archive_failed",
                    "the desktop did not confirm session archive",
                ))
            }
        })
    }

    fn list_archived_sessions(&self, limit: usize) -> BackendFuture<'_, Vec<AgentSession>> {
        let page = self.list_archived_sessions_page(limit, 0);
        Box::pin(async move { page.await.map(|page| page.sessions) })
    }

    fn list_archived_sessions_page(
        &self,
        limit: usize,
        offset: usize,
    ) -> BackendFuture<'_, vibex_core::ArchivedSessionPage> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ListArchivedSessions(
                vibex_core::RemoteAgentArchivedSessionListRequest {
                    auth: this.auth(),
                    limit: limit.min(vibex_core::MAX_ARCHIVED_SESSION_PAGE_SIZE) as u32,
                    offset: offset.min(u32::MAX as usize) as u32,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let response = decode::<vibex_core::RemoteAgentArchivedSessionListResponse>(value)?;
            let total_count = response
                .total_count
                .map(|count| count as usize)
                .unwrap_or_else(|| offset.saturating_add(response.sessions.len()));
            let has_more =
                response.has_more || offset.saturating_add(response.sessions.len()) < total_count;
            Ok(vibex_core::ArchivedSessionPage {
                sessions: response.sessions,
                total_count,
                has_more,
            })
        })
    }

    fn unarchive_session(
        &self,
        request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'_, AgentSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::UnarchiveSession(RemoteAgentSessionActionRequest {
                auth: this.auth(),
                session_id: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            decode::<RemoteAgentUnarchiveSessionResponse>(value).map(|response| response.session)
        })
    }

    fn delete_session(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::DeleteSession(RemoteAgentSessionActionRequest {
                auth: this.auth(),
                session_id: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let response = decode::<RemoteAgentSessionActionResponse>(value)?;
            if response.completed {
                Ok(())
            } else {
                Err(BackendError::failed(
                    "remote_agent_session_delete_failed",
                    "the desktop did not confirm session deletion",
                ))
            }
        })
    }

    fn search_sessions(
        &self,
        query: String,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::RemoteAgentSessionSearchHit>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::SearchSessions(vibex_core::RemoteAgentSearchSessionsRequest {
                    auth: this.auth(),
                    query,
                    limit: Some(limit),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentSearchSessionsResponse>(value)?.hits)
        })
    }

    fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::ListRuntimeOptions(RemoteAgentRuntimeOptionsRequest {
                    auth: this.auth(),
                    supports_agent_account_auth: true,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentRuntimeOptionsResponse>(value)?.catalog)
        })
    }

    fn probe_agent_runtime_options(
        &self,
        request: MutationRequest<AgentRuntimeOptionProbeRequest>,
    ) -> BackendFuture<'_, AgentRuntimeOptionProbeResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::ProbeAgentRuntimeOptions(
                vibex_core::RemoteAgentProbeRuntimeOptionsRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentProbeRuntimeOptionsResponse>(value)?.result)
        })
    }

    fn list_agent_auth_contexts(&self) -> BackendFuture<'_, Vec<AgentAuthContext>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ListAuthContexts(RemoteAgentAuthContextListRequest {
                auth: this.auth(),
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthContextListResponse>(value)?.contexts)
        })
    }

    fn ensure_default_agent_auth_context(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthContext> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::EnsureDefaultAuthContext(
                vibex_core::RemoteAgentEnsureDefaultAuthContextRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentEnsureDefaultAuthContextResponse>(value)?.context)
        })
    }

    fn refresh_agent_auth_methods(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthCatalog> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::RefreshAuthMethods(
                vibex_core::RemoteAgentRefreshAuthMethodsRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRefreshAuthMethodsResponse>(value)?.catalog)
        })
    }

    fn list_agent_auth_methods(&self, agent_id: AgentId) -> BackendFuture<'_, AgentAuthCatalog> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ListAuthMethods(RemoteAgentAuthMethodListRequest {
                auth: this.auth(),
                agent_id,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthMethodListResponse>(value)?.catalog)
        })
    }

    fn update_agent_auth_environment(
        &self,
        request: MutationRequest<AgentAuthEnvironmentUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::UpdateAuthEnvironment(
                vibex_core::RemoteAgentUpdateAuthEnvironmentRequest::from_request(
                    this.auth(),
                    request.payload,
                ),
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateAuthEnvironmentResponse>(value)?.profile)
        })
    }

    fn logout_agent(&self, request: MutationRequest<AgentLogoutRequest>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::LogoutAgent(vibex_core::RemoteAgentLogoutRequest {
                auth: this.auth(),
                agent_id: request.payload.agent_id,
                provider_profile_id: request.payload.provider_profile_id,
            });
            this.rpc(
                RemoteOperationKind::AgentSession,
                payload,
                Some(request.request_id),
                Some((&key, request.expected_revision.as_deref(), None)),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
            Ok(())
        })
    }

    fn discover_agent_owned_model_catalog(
        &self,
        request: AgentModelOwnedCatalogRequest,
    ) -> BackendFuture<'_, Vec<ProviderConfiguredModel>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::DiscoverOwnedModelCatalog(
                vibex_core::RemoteAgentOwnedModelCatalogRequest {
                    auth: this.auth(),
                    agent_id: request.agent_id,
                    provider_profile_id: request.provider_profile_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentOwnedModelCatalogResponse>(value)?.models)
        })
    }

    fn discover_agent_commands(
        &self,
        request: AgentCommandDiscoverRequest,
    ) -> BackendFuture<'_, AgentCommandDiscovery> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::DiscoverCommands(
                vibex_core::RemoteAgentDiscoverCommandsRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentDiscoverCommandsResponse>(value)?.discovery)
        })
    }

    fn session_token_usage(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::AgentTokenUsage>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetSessionTokenUsage(
                vibex_core::RemoteAgentSessionTokenUsageRequest {
                    auth: this.auth(),
                    session_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentSessionTokenUsageResponse>(value)?.usage)
        })
    }

    fn session_turn_token_usage(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentSessionTurnTokenUsage>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetSessionTurnTokenUsage(
                vibex_core::RemoteAgentSessionTurnTokenUsageRequest {
                    auth: this.auth(),
                    session_id,
                },
            );
            match this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await
            {
                Ok(value) => Ok(
                    decode::<vibex_core::RemoteAgentSessionTurnTokenUsageResponse>(value)?.turns,
                ),
                Err(_) => Ok(Vec::new()),
            }
        })
    }

    fn usage_statistics(
        &self,
        request: AgentUsageStatisticsRequest,
    ) -> BackendFuture<'_, AgentUsageStatistics> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::UsageStatistics(
                vibex_core::RemoteAgentUsageStatisticsRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUsageStatisticsResponse>(value)?.statistics)
        })
    }

    fn agent_subscription_quota(
        &self,
        agent_id: AgentId,
        force_refresh: bool,
    ) -> BackendFuture<'_, AgentSubscriptionQuota> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetSubscriptionQuota(
                vibex_core::RemoteAgentSubscriptionQuotaRequest {
                    auth: this.auth(),
                    agent_id,
                    force_refresh,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentSubscriptionQuotaResponse>(value)?.quota)
        })
    }

    fn list_agent_subscription_quotas(
        &self,
        force_refresh: bool,
    ) -> BackendFuture<'_, AgentSubscriptionQuotaList> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ListSubscriptionQuotas(
                vibex_core::RemoteAgentSubscriptionQuotaListRequest {
                    auth: this.auth(),
                    force_refresh,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentSubscriptionQuotaListResponse>(value)?.list)
        })
    }

    fn execute_agent_command(
        &self,
        request: MutationRequest<AgentCommandExecuteRequest>,
    ) -> BackendFuture<'_, AgentCommandExecuteResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let mut request_payload = request.payload;
            inline_local_image_attachments(&mut request_payload.attachments).await;
            this.stage_local_non_inlined_attachments(&mut request_payload.attachments)
                .await;
            let payload =
                RemoteAgentRequest::ExecuteCommand(vibex_core::RemoteAgentExecuteCommandRequest {
                    auth: this.auth(),
                    request: request_payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentExecuteCommandResponse>(value)?.result)
        })
    }

    fn agent_message_submission(
        &self,
        request: GetMessageSubmissionRequest,
    ) -> BackendFuture<'_, MessageSubmissionState> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::GetMessageSubmission(RemoteAgentMessageSubmissionRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentMessageSubmissionResponse>(value)?.submission)
        })
    }

    fn authenticate_agent(
        &self,
        request: MutationRequest<AgentAuthenticateRequest>,
    ) -> BackendFuture<'_, AgentAuthenticateResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::AuthenticateAgent(
                vibex_core::RemoteAgentAuthenticateRequest::from_request(
                    this.auth(),
                    request.payload,
                ),
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let response = decode::<vibex_core::RemoteAgentAuthenticateResponse>(value)?;
            Ok(AgentAuthenticateResult {
                method_id: response.method_id,
                terminal: response.terminal,
            })
        })
    }

    fn cancel_agent_authentication(
        &self,
        request: MutationRequest<AgentAuthenticationCancelRequest>,
    ) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::CancelAuthentication(
                vibex_core::RemoteAgentCancelAuthenticationRequest::from_request(
                    this.auth(),
                    request.payload,
                ),
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentCancelAuthenticationResponse>(value)?.cancelled)
        })
    }

    fn authenticate_agent_context(
        &self,
        request: MutationRequest<AgentAuthContextAuthenticateRequest>,
    ) -> BackendFuture<'_, AgentAuthContextAuthenticateResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::AuthenticateContext(RemoteAgentAuthenticateContextRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthenticateContextResponse>(value)?.result)
        })
    }

    fn get_agent_authentication_operation(
        &self,
        operation_id: AgentAuthenticationOperationId,
    ) -> BackendFuture<'_, AgentAuthenticationOperation> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::GetAuthenticationOperation(
                RemoteAgentAuthenticationOperationRequest {
                    auth: this.auth(),
                    operation_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthenticationOperationResponse>(value)?.operation)
        })
    }

    fn forward_agent_auth_callback(
        &self,
        request: MutationRequest<AgentAuthCallbackForwardRequest>,
    ) -> BackendFuture<'_, AgentAuthCallbackForwardResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::ForwardAuthCallback(RemoteAgentForwardAuthCallbackRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentForwardAuthCallbackResponse>(value)?.response)
        })
    }

    fn cancel_agent_context_authentication(
        &self,
        request: MutationRequest<AgentAuthContextCancelAuthenticationRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteAgentRequest::CancelContextAuthentication(
                RemoteAgentCancelContextAuthenticationRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthContextMutationResponse>(value)?.result)
        })
    }

    fn verify_agent_auth_context(
        &self,
        request: MutationRequest<AgentAuthContextVerifyRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::VerifyAuthContext(RemoteAgentVerifyAuthContextRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthContextMutationResponse>(value)?.result)
        })
    }

    fn refresh_agent_auth_models(
        &self,
        request: MutationRequest<AgentAuthContextRefreshModelsRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::RefreshAuthModels(RemoteAgentRefreshAuthModelsRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthContextMutationResponse>(value)?.result)
        })
    }

    fn preview_agent_auth_logout(
        &self,
        auth_context_id: AgentAuthContextId,
    ) -> BackendFuture<'_, AgentAuthContextLogoutPreview> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::PreviewAuthLogout(RemoteAgentAuthLogoutPreviewRequest {
                    auth: this.auth(),
                    auth_context_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthLogoutPreviewResponse>(value)?.preview)
        })
    }

    fn logout_agent_auth_context(
        &self,
        request: MutationRequest<AgentAuthContextLogoutRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::LogoutAuthContext(RemoteAgentLogoutAuthContextRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentAuthContextMutationResponse>(value)?.result)
        })
    }

    fn runtime_selection(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteAgentRequest::GetRuntimeSelection(RemoteAgentRuntimeSelectionRequest {
                    auth: this.auth(),
                    session_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteAgentRuntimeSelectionResponse>(value)?.state)
        })
    }

    fn set_desired_runtime(
        &self,
        request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::SetDesiredRuntime(RemoteAgentSetDesiredRuntimeRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentSetDesiredRuntimeResponse>(value)?.state)
        })
    }

    fn cancel_runtime_switch(
        &self,
        request: MutationRequest<CancelAgentSessionRuntimeSwitchRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteAgentRequest::CancelRuntimeSwitch(RemoteAgentCancelRuntimeSwitchRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::AgentSession,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteAgentCancelRuntimeSwitchResponse>(value)?.state)
        })
    }
}

impl SidebarBackend for WebRemoteBackend {
    fn sidebar_organization(
        &self,
    ) -> BackendFuture<'_, vibex_core::RemoteSidebarOrganizationSnapshot> {
        Box::pin(WebRemoteBackend::sidebar_organization(self))
    }

    fn mutate_sidebar_organization(
        &self,
        mutation: vibex_core::RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> BackendFuture<'_, vibex_core::RemoteSidebarOrganizationSnapshot> {
        Box::pin(WebRemoteBackend::mutate_sidebar_organization(
            self,
            mutation,
            expected_revision,
        ))
    }
}

impl WorkspaceBackend for WebRemoteBackend {
    fn supports_project_port(&self) -> bool {
        self.transport.server_info().is_some_and(|info| {
            info.capabilities.iter().any(|capability| {
                capability == vibex_core::project_port::REMOTE_CAPABILITY_PROJECT_PORT_V1
            })
        })
    }

    fn project_port_export_start(
        &self,
        request: MutationRequest<vibex_core::project_port::ProjectPortExportStartRequest>,
    ) -> BackendFuture<'_, vibex_core::project_port::ProjectPortTransferStatus> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::ProjectPortExportStart(
                vibex_core::remote::RemoteProjectPortExportStartRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            // Returns once packing has started; a retry with the same key is
            // answered from the gateway's idempotency record, so a dropped
            // response cannot start a second export.
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::remote::RemoteProjectPortTransferResponse>(value)?.transfer)
        })
    }

    fn project_port_export_status(
        &self,
        transfer_id: String,
    ) -> BackendFuture<'_, vibex_core::project_port::ProjectPortTransferStatus> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::ProjectPortExportStatus(
                vibex_core::remote::RemoteProjectPortTransferRequest {
                    auth: this.auth(),
                    request: vibex_core::project_port::ProjectPortTransferRequest { transfer_id },
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::remote::RemoteProjectPortTransferResponse>(value)?.transfer)
        })
    }

    fn project_port_download_chunk(
        &self,
        request: vibex_core::project_port::ProjectPortChunkRequest,
    ) -> BackendFuture<'_, vibex_core::project_port::ProjectPortChunk> {
        let this = self.clone();
        Box::pin(async move {
            // A read: no request id or mutation contract, so a retry after a
            // dropped response simply reads the same chunk again.
            let payload = RemoteWorkbenchRequest::ProjectPortDownloadChunk(
                vibex_core::remote::RemoteProjectPortChunkRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::remote::RemoteProjectPortChunkResponse>(value)?.chunk)
        })
    }

    fn project_port_release(&self, request: MutationRequest<String>) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::ProjectPortRelease(
                vibex_core::remote::RemoteProjectPortTransferRequest {
                    auth: this.auth(),
                    request: vibex_core::project_port::ProjectPortTransferRequest {
                        transfer_id: request.payload,
                    },
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::remote::RemoteProjectPortReleaseResponse>(value)?.released)
        })
    }

    fn list_workspaces(&self) -> BackendFuture<'_, Vec<WorkspaceSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteWorkbenchRequest::ListWorkspaces(RemoteWorkbenchListWorkspacesRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteWorkbenchListWorkspacesResponse>(value)?
                .workspaces
                .into_iter()
                .map(summary_to_backend)
                .collect())
        })
    }

    fn ensure_temporary_session_root(&self) -> BackendFuture<'_, String> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::EnsureTemporarySessionRoot(
                RemoteWorkbenchTemporarySessionRootRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteWorkbenchTemporarySessionRootResponse>(value)?.root)
        })
    }

    fn browse_authority_directories(
        &self,
        path: Option<String>,
    ) -> BackendFuture<'_, RemoteWorkspaceDirectoryListing> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::BrowseDirectories(
                RemoteWorkbenchBrowseDirectoriesRequest {
                    auth: this.auth(),
                    path,
                },
            );
            // A read: no request id and no mutation contract, so a retry after
            // a dropped response is safe and nothing is cached per path.
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteWorkbenchBrowseDirectoriesResponse>(value)?.listing)
        })
    }

    fn open_workspace(
        &self,
        request: MutationRequest<OpenWorkspaceRequest>,
    ) -> BackendFuture<'_, WorkspaceSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::OpenWorkspace(RemoteWorkbenchOpenWorkspaceRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(summary_to_backend(
                decode::<RemoteWorkbenchOpenWorkspaceResponse>(value)?.summary,
            ))
        })
    }

    fn get_workspace(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, WorkspaceSummary> {
        let this = self.clone();
        Box::pin(async move {
            let workspaces = this.list_workspaces().await?;
            workspaces
                .into_iter()
                .find(|summary| summary.workspace.id == workspace_id)
                .ok_or_else(|| {
                    BackendError::failed("workspace_not_found", "remote workspace was not found")
                })
        })
    }

    fn delete_workspace(&self, request: MutationRequest<WorkspaceId>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::DeleteWorkspace(RemoteWorkbenchDeleteWorkspaceRequest {
                    auth: this.auth(),
                    workspace_id: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let response = decode::<RemoteWorkbenchDeleteWorkspaceResponse>(value)?;
            if response.deleted {
                Ok(())
            } else {
                Err(BackendError::failed(
                    "remote_workspace_delete_failed",
                    "remote desktop did not delete the workspace",
                ))
            }
        })
    }

    fn delete_project(&self, request: MutationRequest<ProjectId>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::DeleteProject(RemoteWorkbenchDeleteProjectRequest {
                    auth: this.auth(),
                    project_id: request.payload,
                });
            this.rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                Some(request.request_id),
                Some((&key, request.expected_revision.as_deref(), None)),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await?;
            Ok(())
        })
    }

    fn rename_project(
        &self,
        request: MutationRequest<RenameProjectRequest>,
    ) -> BackendFuture<'_, ProjectRecord> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::RenameProject(RemoteWorkbenchRenameProjectRequest {
                    auth: this.auth(),
                    project_id: request.payload.project_id,
                    name: request.payload.name,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let response = decode::<RemoteWorkbenchRenameProjectResponse>(value)?;
            Ok(response.project)
        })
    }
}

impl FileBackend for WebRemoteBackend {
    fn file_tree(&self, request: FileTreeRequest) -> BackendFuture<'_, Vec<FileTreeEntry>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::FileListTree(RemoteFileTreeRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteFileTreeResponse>(value)?.entries)
        })
    }

    fn search_files(&self, request: FileSearchRequest) -> BackendFuture<'_, Vec<FileSearchResult>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::FileSearch(RemoteFileSearchRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteFileSearchResponse>(value)?.results)
        })
    }

    fn read_file(&self, request: FileReadRequest) -> BackendFuture<'_, FileReadResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::FileRead(RemoteFileReadRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteFileReadResponse>(value)?.file)
        })
    }

    fn read_file_hex_slice(
        &self,
        request: FileHexSliceRequest,
    ) -> BackendFuture<'_, FileHexSliceResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::FileReadHexSlice(RemoteFileReadHexSliceRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteFileReadHexSliceResponse>(value)?.slice)
        })
    }

    fn read_file_lines_window(
        &self,
        request: FileLinesWindowRequest,
    ) -> BackendFuture<'_, FileLinesWindowResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteWorkbenchRequest::FileReadLinesWindow(RemoteFileReadLinesWindowRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteFileReadLinesWindowResponse>(value)?.window)
        })
    }

    fn read_file_bytes(
        &self,
        workspace_id: WorkspaceId,
        path: String,
        max_bytes: usize,
    ) -> BackendFuture<'_, Vec<u8>> {
        let this = self.clone();
        Box::pin(async move {
            let bytes = WebRemoteBackend::download_file(&this, workspace_id, path).await?;
            if bytes.len() > max_bytes {
                return Err(BackendError::unsupported(
                    "remote_file_too_large",
                    "remote file exceeds the bounded transfer size for this surface",
                ));
            }
            Ok(bytes)
        })
    }

    fn write_file(
        &self,
        request: MutationRequest<FileWriteRequest>,
    ) -> BackendFuture<'_, FileReadResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::FileWrite(RemoteFileWriteRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteFileWriteResponse>(value)?.file)
        })
    }

    fn write_file_bytes(
        &self,
        request: MutationRequest<vibex_core::FileWriteBytesRequest>,
    ) -> BackendFuture<'_, vibex_core::FileWriteBytesResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::FileWriteBytes(vibex_core::RemoteFileWriteBytesRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteFileWriteBytesResponse>(value)?.result)
        })
    }

    fn create_directory(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::FileCreateDirectory(RemoteFileMutationRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteFileCreateDirectoryResponse>(value)?.entry)
        })
    }

    fn copy_path(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::FileCopy(RemoteFileMutationRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteFileCopyResponse>(value)?.entry)
        })
    }

    fn rename_path(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::FileRename(RemoteFileMutationRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteFileRenameResponse>(value)?.entry)
        })
    }

    fn delete_path(&self, request: MutationRequest<FileMutationRequest>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::FileDelete(RemoteFileMutationRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let response: RemoteFileDeleteResponse = decode(value)?;
            if response.deleted {
                Ok(())
            } else {
                Err(BackendError::failed(
                    "remote_file_delete_failed",
                    "remote file was not deleted",
                ))
            }
        })
    }

    fn trash_paths(
        &self,
        workspace_id: WorkspaceId,
        request: MutationRequest<Vec<String>>,
    ) -> BackendFuture<'_, usize> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::FileTrash(vibex_core::RemoteFileTrashRequest {
                auth: this.auth(),
                workspace_id,
                paths: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteFileTrashResponse>(value)?.trashed_count)
        })
    }

    fn format_file(
        &self,
        request: vibex_core::FileFormatRequest,
    ) -> BackendFuture<'_, vibex_core::FileFormatResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::FileFormat(vibex_core::RemoteFileFormatRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::WorkspaceFile,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteFileFormatResponse>(value)?.result)
        })
    }
}

impl GitBackend for WebRemoteBackend {
    fn git_status(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::GitStatus(RemoteGitStatusRequest {
                auth: this.auth(),
                workspace_id,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteGitStatusResponse>(value)?.status)
        })
    }

    fn git_diff(&self, request: GitDiffRequest) -> BackendFuture<'_, GitDiffResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::GitDiff(RemoteGitDiffRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteGitDiffResponse>(value)?.diff)
        })
    }

    fn git_worktree_eligibility(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitProjectEligibility> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::GitWorktreeEligibility(
                RemoteGitWorktreeEligibilityRequest {
                    auth: this.auth(),
                    workspace_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteGitWorktreeEligibilityResponse>(value)?.eligibility)
        })
    }

    fn git_worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitWorktreeLifecycleSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteWorkbenchRequest::GitWorktreeSnapshot(RemoteGitWorktreeSnapshotRequest {
                    auth: this.auth(),
                    workspace_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteGitWorktreeSnapshotResponse>(value)?.snapshot)
        })
    }

    fn git_worktree_create(
        &self,
        request: MutationRequest<GitWorktreeCreateRequest>,
    ) -> BackendFuture<'_, GitWorktreeCreateResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::GitWorktreeCreate(
                vibex_core::RemoteGitWorktreeCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                    expected_revision: request.expected_revision,
                    idempotency_key: request.idempotency_key,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteGitWorktreeCreateResponse>(value)?.result)
        })
    }

    fn git_worktree_readiness(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, Option<GitWorktreeReadinessRecord>> {
        let this = self.clone();
        Box::pin(async move {
            let snapshot = this.git_worktree_snapshot(workspace_id.clone()).await?;
            Ok(snapshot
                .readiness
                .into_iter()
                .find(|readiness| readiness.workspace_id == workspace_id))
        })
    }

    fn git_worktree_set_readiness(
        &self,
        request: MutationRequest<GitWorktreeReadinessRequest>,
    ) -> BackendFuture<'_, GitWorktreeReadinessRecord> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::GitWorktreeSetReadiness(
                vibex_core::RemoteGitWorktreeReadinessRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteGitWorktreeReadinessResponse>(value)?.record)
        })
    }

    fn git_worktree_merge_plan(
        &self,
        request: GitWorktreeMergeRequest,
    ) -> BackendFuture<'_, GitWorktreeMergePlan> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::GitWorktreeMergePlan(
                vibex_core::RemoteGitWorktreeMergePlanRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteGitWorktreeMergePlanResponse>(value)?.plan)
        })
    }

    fn git_worktree_merge(
        &self,
        request: MutationRequest<GitWorktreeMergeRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeMerge(vibex_core::RemoteGitWorktreeMergeRequest {
                auth,
                request,
            })
        })
    }

    fn git_worktree_resolve_conflict(
        &self,
        request: MutationRequest<GitWorktreeConflictResolveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeResolveConflict(
                vibex_core::RemoteGitWorktreeConflictResolveRequest { auth, request },
            )
        })
    }

    fn git_worktree_stage_conflicts(
        &self,
        request: MutationRequest<GitWorktreeConflictStageRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeStageConflicts(
                vibex_core::RemoteGitWorktreeConflictStageRequest { auth, request },
            )
        })
    }

    fn git_worktree_bind_assistance_session(
        &self,
        request: MutationRequest<GitWorktreeAssistanceSessionRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeBindAssistanceSession(
                vibex_core::RemoteGitWorktreeAssistanceSessionRequest { auth, request },
            )
        })
    }

    fn git_worktree_continue_merge(
        &self,
        request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeContinueMerge(
                vibex_core::RemoteGitWorktreeOperationRequest { auth, request },
            )
        })
    }

    fn git_worktree_abort_merge(
        &self,
        request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeAbortMerge(
                vibex_core::RemoteGitWorktreeOperationRequest { auth, request },
            )
        })
    }

    fn git_worktree_archive_preflight(
        &self,
        request: GitWorktreeArchiveRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        self.remote_worktree_preflight(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeArchivePreflight(
                vibex_core::RemoteGitWorktreeArchiveRequest { auth, request },
            )
        })
    }

    fn git_worktree_archive(
        &self,
        request: MutationRequest<GitWorktreeArchiveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeArchive(
                vibex_core::RemoteGitWorktreeArchiveRequest { auth, request },
            )
        })
    }

    fn git_worktree_restore_preflight(
        &self,
        request: GitWorktreeRestoreRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        self.remote_worktree_preflight(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeRestorePreflight(
                vibex_core::RemoteGitWorktreeRestoreRequest { auth, request },
            )
        })
    }

    fn git_worktree_restore(
        &self,
        request: MutationRequest<GitWorktreeRestoreRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeRestore(
                vibex_core::RemoteGitWorktreeRestoreRequest { auth, request },
            )
        })
    }

    fn git_worktree_discard_preflight(
        &self,
        request: GitWorktreeDiscardRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        self.remote_worktree_preflight(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeDiscardPreflight(
                vibex_core::RemoteGitWorktreeDiscardRequest { auth, request },
            )
        })
    }

    fn git_worktree_discard(
        &self,
        request: MutationRequest<GitWorktreeDiscardRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        self.remote_worktree_mutation(request, |auth, request| {
            RemoteWorkbenchRequest::GitWorktreeDiscard(
                vibex_core::RemoteGitWorktreeDiscardRequest { auth, request },
            )
        })
    }

    fn stage(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        self.git_stage_like(request, RemoteWorkbenchRequest::GitStage)
    }

    fn unstage(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        self.git_stage_like(request, RemoteWorkbenchRequest::GitUnstage)
    }

    fn commit(
        &self,
        request: MutationRequest<GitCommitRequest>,
    ) -> BackendFuture<'_, GitCommitResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::GitCommit(RemoteGitCommitRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteGitCommitResponse>(value)?.result)
        })
    }

    fn git_history(&self, request: GitHistoryRequest) -> BackendFuture<'_, GitHistoryResponse> {
        let this = self.clone();
        Box::pin(async move { WebRemoteBackend::git_history(&this, request).await })
    }

    fn git_commit_detail(
        &self,
        request: GitCommitDetailRequest,
    ) -> BackendFuture<'_, GitCommitDetail> {
        let this = self.clone();
        Box::pin(async move { WebRemoteBackend::git_commit_detail(&this, request).await })
    }

    fn git_blame(
        &self,
        request: vibex_core::GitBlameRequest,
    ) -> BackendFuture<'_, vibex_core::GitBlameResponse> {
        let this = self.clone();
        Box::pin(async move {
            let workspace_id = request.workspace_id.clone();
            let payload = RemoteWorkbenchRequest::GitBlame(RemoteGitBlameRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let blame = decode::<RemoteGitBlameResponse>(value)?.blame;
            if blame.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(blame)
        })
    }

    fn git_branch_list(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitBranchListResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::GitBranchList(RemoteGitBranchListRequest {
                auth: this.auth(),
                workspace_id: workspace_id.clone(),
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let branches = decode::<RemoteGitBranchListResponse>(value)?.branches;
            if branches.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(branches)
        })
    }

    fn git_branch_checkout(
        &self,
        request: MutationRequest<GitBranchCheckoutRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace_id = request.payload.workspace_id.clone();
            let request_id = request.request_id.clone();
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::GitBranchCheckout(RemoteGitBranchCheckoutRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
            if status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(status)
        })
    }

    fn git_apply_patch(
        &self,
        request: MutationRequest<vibex_core::GitApplyPatchRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace_id = request.payload.workspace_id.clone();
            let request_id = request.request_id.clone();
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::GitApplyPatch(vibex_core::RemoteGitApplyPatchRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
            if status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(status)
        })
    }

    fn git_branch_delete(
        &self,
        request: MutationRequest<vibex_core::GitBranchDeleteRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace_id = request.payload.workspace_id.clone();
            let request_id = request.request_id.clone();
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::GitBranchDelete(vibex_core::RemoteGitBranchDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
            if status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(status)
        })
    }

    fn git_branch_rename(
        &self,
        request: MutationRequest<vibex_core::GitBranchRenameRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace_id = request.payload.workspace_id.clone();
            let request_id = request.request_id.clone();
            let key = Self::mutation_key(&request);
            let payload =
                RemoteWorkbenchRequest::GitBranchRename(vibex_core::RemoteGitBranchRenameRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
            if status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(status)
        })
    }

    fn git_branch_create(
        &self,
        request: MutationRequest<GitBranchCreateRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace_id = request.payload.workspace_id.clone();
            let request_id = request.request_id.clone();
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::GitBranchCreate(RemoteGitBranchCreateRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
            if status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(status)
        })
    }

    fn git_worktree_rename_branch(
        &self,
        workspace_id: WorkspaceId,
        new_branch: String,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let request_id = vibex_core::RequestId::new();
            let idempotency_key = format!("worktree-rename:{}", request_id.as_str());
            let payload = RemoteWorkbenchRequest::GitWorktreeRenameBranch(
                RemoteGitWorktreeRenameBranchRequest {
                    auth: this.auth(),
                    workspace_id,
                    new_branch,
                },
            );
            this.rpc(
                RemoteOperationKind::Git,
                payload,
                Some(request_id),
                Some((&idempotency_key, None, None)),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await?;
            Ok(())
        })
    }

    fn git_revert(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let workspace_id = request.payload.workspace_id.clone();
            let payload = RemoteWorkbenchRequest::GitRevert(RemoteGitStageRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let status = decode::<RemoteGitStatusMutationResponse>(value)?.status;
            if status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(status)
        })
    }

    fn git_remote_action(
        &self,
        request: MutationRequest<GitRemoteActionRequest>,
    ) -> BackendFuture<'_, GitRemoteActionResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let workspace_id = request.payload.workspace_id.clone();
            let payload = RemoteWorkbenchRequest::GitRemoteAction(RemoteGitRemoteActionRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let result = decode::<RemoteGitRemoteActionResponse>(value)?.result;
            if result.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(result)
        })
    }

    fn git_merge(
        &self,
        request: MutationRequest<GitMergeRequest>,
    ) -> BackendFuture<'_, GitMergeResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let workspace_id = request.payload.workspace_id.clone();
            let payload = RemoteWorkbenchRequest::GitMerge(RemoteGitMergeRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let result = decode::<RemoteGitMergeResponse>(value)?.result;
            if result.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(result)
        })
    }

    fn git_rebase(
        &self,
        request: MutationRequest<GitRebaseRequest>,
    ) -> BackendFuture<'_, GitRebaseResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let workspace_id = request.payload.workspace_id.clone();
            let payload = RemoteWorkbenchRequest::GitRebase(RemoteGitRebaseRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let result = decode::<RemoteGitRebaseResponse>(value)?.result;
            if result.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(result)
        })
    }

    fn git_stash(
        &self,
        request: MutationRequest<GitStashRequest>,
    ) -> BackendFuture<'_, GitStashResult> {
        let this = self.clone();
        Box::pin(async move {
            let is_read_only = request.payload.action == GitStashAction::List;
            if !is_read_only {
                request.validate()?;
            }
            let key = (!is_read_only).then(|| Self::mutation_key(&request));
            let workspace_id = request.payload.workspace_id.clone();
            let request_id = (!is_read_only).then_some(request.request_id);
            let expected_revision = request.expected_revision;
            let payload = RemoteWorkbenchRequest::GitStash(RemoteGitStashRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    request_id,
                    key.as_deref()
                        .map(|key| (key, expected_revision.as_deref(), None)),
                    if is_read_only {
                        vibex_core::RemoteTimeoutClass::Standard
                    } else {
                        vibex_core::RemoteTimeoutClass::LongRunning
                    },
                )
                .await?;
            let result = decode::<RemoteGitStashResponse>(value)?.result;
            if result.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(result)
        })
    }

    fn git_stash_detail(
        &self,
        request: GitStashDetailRequest,
    ) -> BackendFuture<'_, GitStashDetail> {
        let this = self.clone();
        Box::pin(async move {
            let workspace_id = request.workspace_id.clone();
            let payload = RemoteWorkbenchRequest::GitStashDetail(RemoteGitStashDetailRequest {
                auth: this.auth(),
                request,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let detail = decode::<RemoteGitStashDetailResponse>(value)?.detail;
            if detail.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(detail)
        })
    }
}

impl WebRemoteBackend {
    /// Sends one managed-worktree mutation with the operation metadata the
    /// authority records for a local create, and decodes the shared operation
    /// record every lifecycle mutation returns.
    fn remote_worktree_mutation<T, F>(
        &self,
        request: MutationRequest<T>,
        payload: F,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord>
    where
        T: Send + 'static,
        F: FnOnce(vibex_core::RemoteAuthProof, T) -> RemoteWorkbenchRequest + Send + 'static,
    {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = payload(this.auth(), request.payload);
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteGitWorktreeOperationResponse>(value)?.record)
        })
    }

    /// Reads one destructive-worktree preflight. Preflights are planning reads,
    /// so they carry no mutation metadata.
    fn remote_worktree_preflight<T, F>(
        &self,
        request: T,
        payload: F,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight>
    where
        T: Send + 'static,
        F: FnOnce(vibex_core::RemoteAuthProof, T) -> RemoteWorkbenchRequest + Send + 'static,
    {
        let this = self.clone();
        Box::pin(async move {
            let payload = payload(this.auth(), request);
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteGitWorktreePreflightResponse>(value)?.preflight)
        })
    }

    fn git_stage_like(
        &self,
        request: MutationRequest<GitStageRequest>,
        constructor: fn(vibex_core::RemoteGitStageRequest) -> RemoteWorkbenchRequest,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace_id = request.payload.workspace_id.clone();
            let key = Self::mutation_key(&request);
            let payload = constructor(RemoteGitStageRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Git,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            let response: RemoteGitStatusMutationResponse = decode(value)?;
            if response.status.workspace_id != workspace_id {
                return Err(BackendError::failed(
                    "remote_git_workspace_mismatch",
                    "remote Git response workspace does not match the request",
                ));
            }
            Ok(response.status)
        })
    }
}

#[derive(Default)]
struct MemoryFileChunkSink {
    bytes: Vec<u8>,
}

impl FileChunkSink for MemoryFileChunkSink {
    fn write_chunk(
        &mut self,
        _descriptor: &crate::binary::FileChunkDescriptor,
        bytes: &[u8],
    ) -> Result<(), crate::binary::FileChunkError> {
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn finish(
        &mut self,
        _checksum_sha256: Option<&str>,
    ) -> Result<(), crate::binary::FileChunkError> {
        Ok(())
    }

    fn cancel(&mut self) {}
}

struct RemoteTerminalSubscription {
    backend: Arc<WebRemoteBackend>,
    terminal_id: TerminalId,
    next_sequence: i64,
    attachment_id: String,
    attached: bool,
    ended: bool,
    buffer: TerminalBinaryBuffer,
}

impl Drop for RemoteTerminalSubscription {
    fn drop(&mut self) {
        if self.attached {
            let transport = self.backend.transport.clone();
            let attachment_id = self.attachment_id.clone();
            #[cfg(not(target_family = "wasm"))]
            crate::transport::spawn_background(async move {
                let _ = transport.detach(attachment_id).await;
            });
        }
    }
}

impl TerminalFrameSubscription for RemoteTerminalSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<TerminalFrameBatch>> {
        let backend = self.backend.clone();
        Box::pin(async move {
            if self.ended {
                return Ok(None);
            }
            if !self.attached {
                let snapshot = backend.terminal_snapshot(self.terminal_id.clone()).await?;
                let requested_sequence = self.next_sequence.max(1) as u64;
                let accepted = backend
                    .transport
                    .attach(vibex_core::RemoteAttachRequestV2 {
                        attachment_id: self.attachment_id.clone(),
                        kind: vibex_core::RemoteAttachmentKind::Terminal,
                        resource_id: self.terminal_id.as_str().to_string(),
                        scope_id: Some(snapshot.session.workspace_id.as_str().to_string()),
                        generation: backend.transport.state().session_epoch.unwrap_or(0),
                        after_sequence: requested_sequence,
                    })
                    .await?;
                if accepted.generation != backend.transport.state().session_epoch.unwrap_or(0)
                    || accepted.snapshot_required
                {
                    self.buffer.require_reset(requested_sequence as i64);
                }
                self.attached = true;
            }
            loop {
                match backend
                    .transport
                    .next_binary_event_for(Some(self.terminal_id.as_str().to_string()))
                    .await?
                {
                    Some(RemoteTransportEvent::Binary(frame))
                        if frame.header.stream_id == self.terminal_id.as_str() =>
                    {
                        let eof = frame.header.end_of_stream;
                        if (!eof || !frame.payload.is_empty() || frame.header.snapshot)
                            && self.buffer.push_frame(&frame).is_err()
                        {
                            // A gap/rebuild is represented by a reset batch;
                            // never append bytes across an unknown cursor.  A
                            // fresh buffer starts at the received frame so the
                            // caller gets the first rebuild byte instead of
                            // silently dropping it.
                            let sequence = i64::try_from(frame.header.sequence)
                                .unwrap_or(i64::MAX)
                                .max(1);
                            self.buffer =
                                TerminalBinaryBuffer::new(self.terminal_id.clone(), 128, sequence);
                            self.buffer.require_reset(sequence);
                            let _ = self.buffer.push_frame(&frame);
                        }
                        if eof {
                            self.ended = true;
                            if let Some(batch) = self.buffer.take_batch() {
                                self.next_sequence = batch.next_sequence;
                                return Ok(Some(batch));
                            }
                            return Ok(None);
                        }
                        if let Some(batch) = self.buffer.take_batch() {
                            self.next_sequence = batch.next_sequence;
                            return Ok(Some(batch));
                        }
                    }
                    Some(RemoteTransportEvent::Closed) | None => return Ok(None),
                    Some(_) => {}
                }
            }
        })
    }
}

/// The remote browser seam.
///
/// Browser frames and input over Remote v2 are an explicit later phase. Every
/// call therefore reports `remote_browser_unavailable` with the reason, instead
/// of pretending the operation ran or leaving the panel to wait for frames that
/// will never arrive. Agent-side browser tools are unaffected: they run inside
/// Remote v2 embedded-browser RPC + binary screencast transport.
impl WebRemoteBackend {
    async fn browser_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemoteBrowserAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::BrowserRpc(vibex_core::RemoteBrowserRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn browser_rpc_unit(
        &self,
        action: vibex_core::RemoteBrowserAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::BrowserRpc(vibex_core::RemoteBrowserRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn phone_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemotePhoneAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteDeviceRequest::PhoneRpc(vibex_core::RemotePhoneRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::DeviceManagement,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn phone_rpc_unit(
        &self,
        action: vibex_core::RemotePhoneAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteDeviceRequest::PhoneRpc(vibex_core::RemotePhoneRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::DeviceManagement,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn computer_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemoteComputerAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::ComputerRpc(vibex_core::RemoteComputerRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn computer_rpc_unit(
        &self,
        action: vibex_core::RemoteComputerAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::ComputerRpc(vibex_core::RemoteComputerRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn data_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemoteDataAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::DataRpc(vibex_core::RemoteDataRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn data_rpc_unit(
        &self,
        action: vibex_core::RemoteDataAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::DataRpc(vibex_core::RemoteDataRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn archive_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemoteArchiveAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::ArchiveRpc(vibex_core::RemoteArchiveRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn archive_rpc_unit(
        &self,
        action: vibex_core::RemoteArchiveAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::ArchiveRpc(vibex_core::RemoteArchiveRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn media_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemoteMediaAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::MediaRpc(vibex_core::RemoteMediaRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn media_rpc_unit(
        &self,
        action: vibex_core::RemoteMediaAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::MediaRpc(vibex_core::RemoteMediaRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn pdf_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemotePdfAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::PdfRpc(vibex_core::RemotePdfRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn pdf_rpc_unit(
        &self,
        action: vibex_core::RemotePdfAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::PdfRpc(vibex_core::RemotePdfRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn office_rpc<T: DeserializeOwned>(
        &self,
        action: vibex_core::RemoteOfficeAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        let payload = RemoteWorkbenchRequest::OfficeRpc(vibex_core::RemoteOfficeRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        decode(value)
    }

    async fn office_rpc_unit(
        &self,
        action: vibex_core::RemoteOfficeAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<()> {
        let payload = RemoteWorkbenchRequest::OfficeRpc(vibex_core::RemoteOfficeRpcRequest {
            auth: self.auth(),
            action,
        });
        let _ = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                None,
                None,
                timeout,
            )
            .await?;
        Ok(())
    }

    async fn office_mutation_rpc<R, T: DeserializeOwned>(
        &self,
        request: MutationRequest<R>,
        build_action: impl FnOnce(R) -> vibex_core::RemoteOfficeAction,
        timeout: vibex_core::RemoteTimeoutClass,
    ) -> BackendResult<T> {
        request.validate()?;
        let key = Self::mutation_key(&request);
        let expected_revision = request.expected_revision.clone();
        let request_id = request.request_id;
        let action = build_action(request.payload);
        let payload = RemoteWorkbenchRequest::OfficeRpc(vibex_core::RemoteOfficeRpcRequest {
            auth: self.auth(),
            action,
        });
        let value = self
            .rpc(
                RemoteOperationKind::WorkspaceFile,
                payload,
                Some(request_id),
                Some((&key, expected_revision.as_deref(), None)),
                timeout,
            )
            .await?;
        decode(value)
    }
}

struct RemoteBrowserFrameSubscription {
    backend: Arc<WebRemoteBackend>,
    tab_id: BrowserTabId,
    quality: vibex_core::BrowserCaptureQuality,
    next_sequence: u64,
    attachment_id: String,
    attached: bool,
    ended: bool,
}

impl Drop for RemoteBrowserFrameSubscription {
    fn drop(&mut self) {
        if self.attached {
            let transport = self.backend.transport.clone();
            let attachment_id = self.attachment_id.clone();
            #[cfg(not(target_family = "wasm"))]
            crate::transport::spawn_background(async move {
                let _ = transport.detach(attachment_id).await;
            });
        }
    }
}

impl BrowserFrameSubscription for RemoteBrowserFrameSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<BrowserFrameBatch>> {
        let backend = self.backend.clone();
        Box::pin(async move {
            if self.ended {
                return Ok(None);
            }
            if !self.attached {
                let scope_id = match self.quality {
                    vibex_core::BrowserCaptureQuality::High => "high",
                    vibex_core::BrowserCaptureQuality::Standard => "standard",
                };
                let accepted = backend
                    .transport
                    .attach(vibex_core::RemoteAttachRequestV2 {
                        attachment_id: self.attachment_id.clone(),
                        kind: vibex_core::RemoteAttachmentKind::Browser,
                        resource_id: self.tab_id.as_str().to_string(),
                        scope_id: Some(scope_id.to_string()),
                        generation: backend.transport.state().session_epoch.unwrap_or(0),
                        after_sequence: self.next_sequence,
                    })
                    .await?;
                self.attached = true;
                if accepted.snapshot_required {
                    self.ended = true;
                    return Ok(None);
                }
            }
            let stream_id = self.tab_id.as_str().to_string();
            loop {
                match backend
                    .transport
                    .next_binary_event_for(Some(stream_id.clone()))
                    .await?
                {
                    Some(RemoteTransportEvent::Binary(frame))
                        if frame.header.kind == vibex_core::RemoteBinaryFrameKind::BrowserFrame
                            && frame.header.stream_id == stream_id =>
                    {
                        if frame.header.end_of_stream && frame.payload.is_empty() {
                            self.ended = true;
                            return Ok(None);
                        }
                        let (decoded, dropped_frames) =
                            vibex_core::decode_browser_frame_wire(&frame.payload)?;
                        let reset_required = decoded.sequence
                            > self.next_sequence.saturating_add(1)
                            && self.next_sequence != 0;
                        self.next_sequence = decoded.sequence;
                        if frame.header.end_of_stream {
                            self.ended = true;
                        }
                        return Ok(Some(BrowserFrameBatch {
                            tab_id: self.tab_id.clone(),
                            frame: Some(decoded),
                            next_sequence: self.next_sequence,
                            dropped_frames,
                            reset_required,
                        }));
                    }
                    Some(RemoteTransportEvent::Closed) | None => {
                        self.ended = true;
                        return Ok(None);
                    }
                    Some(_) => {}
                }
            }
        })
    }
}

impl BrowserBackend for WebRemoteBackend {
    fn browser_availability(&self) -> BackendFuture<'_, BrowserAvailability> {
        let this = self.clone();
        Box::pin(async move {
            if !this
                .capabilities
                .lock()
                .map(|c| c.browser.supports(BackendOperation::BrowserAvailability))
                .unwrap_or(false)
            {
                return Ok(BrowserAvailability::unavailable(
                    BrowserUnavailableReason::RemoteRuntimeUnsupported,
                    Some(
                        "The paired remote runtime does not advertise Remote v2 browser streaming."
                            .to_string(),
                    ),
                ));
            }
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::Availability,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn list_browser_sessions(&self) -> BackendFuture<'_, Vec<BrowserSession>> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::ListSessions,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn browser_session_snapshot(
        &self,
        session_id: BrowserSessionId,
    ) -> BackendFuture<'_, BrowserSessionSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::SessionSnapshot { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn browser_ledger(
        &self,
        session_id: BrowserSessionId,
    ) -> BackendFuture<'_, Vec<BrowserActionRecord>> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::Ledger { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn ensure_browser_session(
        &self,
        request: MutationRequest<BrowserSessionOpenRequest>,
    ) -> BackendFuture<'_, BrowserSessionId> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::EnsureSession {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn create_browser_tab(
        &self,
        request: MutationRequest<BrowserTabOpenRequest>,
    ) -> BackendFuture<'_, BrowserTab> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::CreateTab {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn close_browser_tab(&self, request: MutationRequest<BrowserTabId>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::CloseTab {
                    tab_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn select_browser_tab(
        &self,
        request: MutationRequest<BrowserTabSelection>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::SelectTab {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn subscribe_browser_frames(
        &self,
        tab_id: BrowserTabId,
        next_sequence: u64,
    ) -> BackendResult<Box<dyn BrowserFrameSubscription>> {
        self.subscribe_browser_frames_with_quality(
            tab_id,
            next_sequence,
            vibex_core::BrowserCaptureQuality::Standard,
        )
    }

    fn subscribe_browser_frames_with_quality(
        &self,
        tab_id: BrowserTabId,
        next_sequence: u64,
        quality: vibex_core::BrowserCaptureQuality,
    ) -> BackendResult<Box<dyn BrowserFrameSubscription>> {
        let supported = self
            .capabilities
            .lock()
            .map(|c| c.browser.supports(BackendOperation::BrowserFrameSubscribe))
            .unwrap_or(false);
        if !supported {
            return Ok(Box::new(UnavailableBrowserSubscription));
        }
        Ok(Box::new(RemoteBrowserFrameSubscription {
            backend: Arc::new(self.clone()),
            tab_id,
            quality,
            next_sequence,
            attachment_id: format!("browser-{}", vibex_core::RequestId::new().as_str()),
            attached: false,
            ended: false,
        }))
    }

    fn set_browser_viewport(
        &self,
        request: MutationRequest<BrowserViewportRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::SetViewport {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn send_browser_input(
        &self,
        request: MutationRequest<BrowserInputRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::SendInput {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn resolve_browser_dialog(
        &self,
        request: MutationRequest<BrowserDialogResolution>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::ResolveDialog {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn stop_browser_screencast(&self, tab_id: BrowserTabId) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::StopScreencast { tab_id },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn navigate_browser_tab(
        &self,
        request: MutationRequest<(BrowserTabId, String)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (tab_id, url) = request.payload;
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::Navigate { tab_id, url },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn reload_browser_tab(
        &self,
        request: MutationRequest<(BrowserTabId, bool)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (tab_id, ignore_cache) = request.payload;
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::Reload {
                    tab_id,
                    ignore_cache,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn go_back_browser_tab(&self, request: MutationRequest<BrowserTabId>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::GoBack {
                    tab_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn go_forward_browser_tab(
        &self,
        request: MutationRequest<BrowserTabId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::GoForward {
                    tab_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn browser_tab_favicon(
        &self,
        tab_id: BrowserTabId,
    ) -> BackendFuture<'_, Option<vibex_core::BrowserFavicon>> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::Favicon { tab_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn browser_selection_text(&self, tab_id: BrowserTabId) -> BackendFuture<'_, String> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::SelectionText { tab_id },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn browser_select_menu_at(
        &self,
        tab_id: BrowserTabId,
        x: f64,
        y: f64,
    ) -> BackendFuture<'_, Option<vibex_core::BrowserSelectMenu>> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::SelectMenuAt { tab_id, x, y },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn choose_browser_select_option(
        &self,
        request: MutationRequest<(BrowserTabId, u32, String)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (tab_id, index, value) = request.payload;
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::ChooseSelectOption {
                    tab_id,
                    index,
                    value,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn browser_element_source_at(
        &self,
        tab_id: BrowserTabId,
        x: f64,
        y: f64,
    ) -> BackendFuture<'_, vibex_core::BrowserElementSource> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::ElementSourceAt { tab_id, x, y },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn highlight_browser_source(
        &self,
        request: MutationRequest<(BrowserTabId, String, u32)>,
    ) -> BackendFuture<'_, vibex_core::SourceElementMatch> {
        let this = self.clone();
        Box::pin(async move {
            let (tab_id, path, line) = request.payload;
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::HighlightSource { tab_id, path, line },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn find_in_browser_page(
        &self,
        tab_id: BrowserTabId,
        query: String,
        forward: bool,
    ) -> BackendFuture<'_, (u32, u32)> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::FindInPage {
                    tab_id,
                    query,
                    forward,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn clear_find_in_browser_page(
        &self,
        request: MutationRequest<BrowserTabId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::ClearFindInPage {
                    tab_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn browser_cursor_at(&self, tab_id: BrowserTabId, x: f64, y: f64) -> BackendFuture<'_, String> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::CursorAt { tab_id, x, y },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn set_browser_downloads_enabled(
        &self,
        request: MutationRequest<bool>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::SetDownloadsEnabled {
                    enabled: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn browser_profile_sources(&self) -> BackendFuture<'_, Vec<vibex_core::BrowserProfileSource>> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::BrowserProfileSources,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn import_browser_login_state(
        &self,
        request: MutationRequest<vibex_core::BrowserLoginImportRequest>,
    ) -> BackendFuture<'_, vibex_core::BrowserLoginImportReport> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::ImportBrowserLoginState {
                    request: request.payload,
                },
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn clear_browser_data(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::BrowserDataClearReport> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::ClearBrowserData,
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn active_browser_agent_control_sessions(&self) -> BackendFuture<'_, Vec<VibexSessionId>> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc(
                vibex_core::RemoteBrowserAction::ActiveAgentControlSessions,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn resume_browser_agent_operations(
        &self,
        request: MutationRequest<BrowserSessionId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.browser_rpc_unit(
                vibex_core::RemoteBrowserAction::ResumeAgentOperations {
                    session_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }
}

/// A frame subscription that immediately reports there is nothing to stream.
struct UnavailableBrowserSubscription;

impl BrowserFrameSubscription for UnavailableBrowserSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<BrowserFrameBatch>> {
        Box::pin(async { Ok(None) })
    }
}

struct RemotePhoneFrameSubscription {
    backend: Arc<WebRemoteBackend>,
    device_id: String,
    attachment_id: String,
    attached: bool,
    ended: bool,
}

impl Drop for RemotePhoneFrameSubscription {
    fn drop(&mut self) {
        if self.attached {
            let transport = self.backend.transport.clone();
            let attachment_id = self.attachment_id.clone();
            #[cfg(not(target_family = "wasm"))]
            crate::transport::spawn_background(async move {
                let _ = transport.detach(attachment_id).await;
            });
        }
    }
}

impl vibex_backend::PhoneFrameSubscription for RemotePhoneFrameSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::PhoneLiveFrame>> {
        let backend = self.backend.clone();
        Box::pin(async move {
            if self.ended {
                return Ok(None);
            }
            if !self.attached {
                let accepted = backend
                    .transport
                    .attach(vibex_core::RemoteAttachRequestV2 {
                        attachment_id: self.attachment_id.clone(),
                        kind: vibex_core::RemoteAttachmentKind::Phone,
                        resource_id: self.device_id.clone(),
                        scope_id: None,
                        generation: backend.transport.state().session_epoch.unwrap_or(0),
                        after_sequence: 0,
                    })
                    .await?;
                self.attached = true;
                if accepted.snapshot_required {
                    self.ended = true;
                    return Ok(None);
                }
            }
            let stream_id = self.device_id.clone();
            loop {
                match backend
                    .transport
                    .next_binary_event_for(Some(stream_id.clone()))
                    .await?
                {
                    Some(RemoteTransportEvent::Binary(frame))
                        if frame.header.kind
                            == vibex_core::RemoteBinaryFrameKind::PhoneScreenFrame
                            && frame.header.stream_id == stream_id =>
                    {
                        if frame.header.end_of_stream && frame.payload.is_empty() {
                            self.ended = true;
                            return Ok(None);
                        }
                        if frame.header.end_of_stream {
                            self.ended = true;
                        }
                        return Ok(Some(vibex_core::PhoneLiveFrame {
                            device_id: self.device_id.clone(),
                            stream_id: frame.header.stream_id,
                            sequence: frame.header.sequence,
                            mime_type: "image/jpeg".to_string(),
                            bytes: frame.payload,
                            received_at_ms: vibex_core::unix_timestamp_ms(),
                        }));
                    }
                    Some(RemoteTransportEvent::Closed) | None => {
                        self.ended = true;
                        return Ok(None);
                    }
                    Some(_) => {}
                }
            }
        })
    }
}

impl vibex_backend::PhoneBackend for WebRemoteBackend {
    fn list_phone_devices(&self) -> BackendFuture<'_, Vec<vibex_core::PhoneDeviceInfo>> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc(
                vibex_core::RemotePhoneAction::ListDevices,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn set_phone_device_allowed(
        &self,
        request: MutationRequest<(String, bool)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (device_id, allowed) = request.payload;
            this.phone_rpc_unit(
                vibex_core::RemotePhoneAction::SetDeviceAllowed { device_id, allowed },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn list_phone_active_leases(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::PhoneActiveLeaseSnapshot>> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc(
                vibex_core::RemotePhoneAction::ListActiveLeases,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_device_status(
        &self,
        device_id: String,
    ) -> BackendFuture<'_, vibex_core::PhoneStatusSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc(
                vibex_core::RemotePhoneAction::DeviceStatus { device_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_user_act(
        &self,
        request: MutationRequest<(String, vibex_core::PhoneActionKind, serde_json::Value)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (device_id, action_kind, params) = request.payload;
            this.phone_rpc_unit(
                vibex_core::RemotePhoneAction::UserAct {
                    device_id,
                    action_kind,
                    params,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_handoff_device(
        &self,
        request: MutationRequest<(String, vibex_core::PhoneHandoffDirection, String)>,
    ) -> BackendFuture<'_, vibex_core::PhoneHandoffResult> {
        let this = self.clone();
        Box::pin(async move {
            let (device_id, direction, reason) = request.payload;
            this.phone_rpc(
                vibex_core::RemotePhoneAction::HandoffDevice {
                    device_id,
                    direction,
                    reason,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_release_device(
        &self,
        request: MutationRequest<(String, bool)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (device_id, close_display) = request.payload;
            this.phone_rpc_unit(
                vibex_core::RemotePhoneAction::ReleaseDevice {
                    device_id,
                    close_display,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_stop_device_control(&self, request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc_unit(
                vibex_core::RemotePhoneAction::StopDeviceControl {
                    device_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_stream_start(
        &self,
        request: MutationRequest<(String, vibex_core::PhoneStreamStartRequest)>,
    ) -> BackendFuture<'_, vibex_core::PhoneStreamResult> {
        let this = self.clone();
        Box::pin(async move {
            let (device_id, stream_req) = request.payload;
            this.phone_rpc(
                vibex_core::RemotePhoneAction::StreamStart {
                    device_id,
                    request: stream_req,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn phone_stream_stop(
        &self,
        request: MutationRequest<String>,
    ) -> BackendFuture<'_, vibex_core::PhoneStreamResult> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc(
                vibex_core::RemotePhoneAction::StreamStop {
                    device_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn set_phone_relay_live_preview(
        &self,
        request: MutationRequest<bool>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc_unit(
                vibex_core::RemotePhoneAction::SetRelayLivePreview {
                    allowed: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn relay_server_allows_phone_live_preview(&self) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            this.phone_rpc(
                vibex_core::RemotePhoneAction::RelayServerAllowsLivePreview,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn subscribe_phone_frames(
        &self,
        device_id: String,
    ) -> BackendResult<Box<dyn vibex_backend::PhoneFrameSubscription>> {
        let supported = self
            .capabilities
            .lock()
            .map(|c| c.phone.supports(BackendOperation::PhoneStream))
            .unwrap_or(false);
        if !supported {
            return Err(BackendError::unsupported(
                "phone_control_unavailable",
                "Live phone frames are unavailable on this remote runtime",
            ));
        }
        Ok(Box::new(RemotePhoneFrameSubscription {
            backend: Arc::new(self.clone()),
            device_id,
            attachment_id: format!("phone-{}", vibex_core::RequestId::new().as_str()),
            attached: false,
            ended: false,
        }))
    }
}

struct RemoteComputerFrameSubscription {
    backend: Arc<WebRemoteBackend>,
    stream_id: String,
    attachment_id: String,
    attached: bool,
    ended: bool,
}

impl Drop for RemoteComputerFrameSubscription {
    fn drop(&mut self) {
        if self.attached {
            let transport = self.backend.transport.clone();
            let attachment_id = self.attachment_id.clone();
            #[cfg(not(target_family = "wasm"))]
            crate::transport::spawn_background(async move {
                let _ = transport.detach(attachment_id).await;
            });
        }
    }
}

impl vibex_backend::ComputerFrameSubscription for RemoteComputerFrameSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::ComputerFrame>> {
        let backend = self.backend.clone();
        Box::pin(async move {
            if self.ended {
                return Ok(None);
            }
            if !self.attached {
                let accepted = backend
                    .transport
                    .attach(vibex_core::RemoteAttachRequestV2 {
                        attachment_id: self.attachment_id.clone(),
                        kind: vibex_core::RemoteAttachmentKind::Computer,
                        resource_id: self.stream_id.clone(),
                        scope_id: None,
                        generation: backend.transport.state().session_epoch.unwrap_or(0),
                        after_sequence: 0,
                    })
                    .await?;
                self.attached = true;
                if accepted.snapshot_required {
                    self.ended = true;
                    return Ok(None);
                }
            }
            let stream_id = self.stream_id.clone();
            loop {
                match backend
                    .transport
                    .next_binary_event_for(Some(stream_id.clone()))
                    .await?
                {
                    Some(RemoteTransportEvent::Binary(frame))
                        if frame.header.kind
                            == vibex_core::RemoteBinaryFrameKind::ComputerFrame
                            && frame.header.stream_id == stream_id =>
                    {
                        if frame.header.end_of_stream && frame.payload.is_empty() {
                            self.ended = true;
                            return Ok(None);
                        }
                        let decoded = vibex_core::decode_computer_frame_wire(&frame.payload)?;
                        if frame.header.end_of_stream {
                            self.ended = true;
                        }
                        return Ok(Some(decoded));
                    }
                    Some(RemoteTransportEvent::Closed) | None => {
                        self.ended = true;
                        return Ok(None);
                    }
                    Some(_) => {}
                }
            }
        })
    }
}

impl vibex_backend::DataBackend for WebRemoteBackend {
    fn open_data_session(
        &self,
        req: vibex_core::OpenDataSessionRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc(
                vibex_core::RemoteDataAction::OpenSession(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn read_data_viewport(
        &self,
        req: vibex_core::ReadDataViewportRequest,
    ) -> BackendFuture<'_, vibex_core::DataViewport> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc(
                vibex_core::RemoteDataAction::ReadViewport(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn execute_data_sql(
        &self,
        req: vibex_core::ExecuteDataSqlRequest,
    ) -> BackendFuture<'_, vibex_core::DataSqlQueryResult> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc(
                vibex_core::RemoteDataAction::ExecuteSql(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn update_data_cells(
        &self,
        req: vibex_core::UpdateDataCellsRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc(
                vibex_core::RemoteDataAction::UpdateCells(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn save_data_document(
        &self,
        req: vibex_core::SaveDataDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc(
                vibex_core::RemoteDataAction::SaveDocument(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn export_data_csv(
        &self,
        req: vibex_core::ExportDataCsvRequest,
    ) -> BackendFuture<'_, vibex_core::DataCsvExport> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc(
                vibex_core::RemoteDataAction::ExportCsv(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn close_data_session(&self, session_id: vibex_core::DataSessionId) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.data_rpc_unit(
                vibex_core::RemoteDataAction::CloseSession { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }
}

impl vibex_backend::ArchiveBackend for WebRemoteBackend {
    fn open_archive_session(
        &self,
        req: vibex_core::OpenArchiveSessionRequest,
    ) -> BackendFuture<'_, vibex_core::ArchiveDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.archive_rpc(
                vibex_core::RemoteArchiveAction::OpenSession(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn read_archive_entry(
        &self,
        req: vibex_core::ReadArchiveEntryRequest,
    ) -> BackendFuture<'_, vibex_core::ArchiveEntryPreview> {
        let this = self.clone();
        Box::pin(async move {
            this.archive_rpc(
                vibex_core::RemoteArchiveAction::ReadEntry(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn extract_archive(
        &self,
        req: vibex_core::ExtractArchiveRequest,
    ) -> BackendFuture<'_, vibex_core::ExtractArchiveResult> {
        let this = self.clone();
        Box::pin(async move {
            this.archive_rpc(
                vibex_core::RemoteArchiveAction::Extract(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn close_archive_session(
        &self,
        session_id: vibex_core::ArchiveSessionId,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.archive_rpc_unit(
                vibex_core::RemoteArchiveAction::CloseSession(
                    vibex_core::CloseArchiveSessionRequest { session_id },
                ),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }
}

impl vibex_backend::MediaBackend for WebRemoteBackend {
    fn open_media_session(
        &self,
        req: vibex_core::OpenMediaSessionRequest,
    ) -> BackendFuture<'_, vibex_core::MediaDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.media_rpc(
                vibex_core::RemoteMediaAction::OpenSession(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn read_media_range(
        &self,
        req: vibex_core::ReadMediaRangeRequest,
    ) -> BackendFuture<'_, vibex_core::MediaRangeChunk> {
        let this = self.clone();
        Box::pin(async move {
            this.media_rpc(
                vibex_core::RemoteMediaAction::ReadRange(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn close_media_session(&self, session_id: vibex_core::MediaSessionId) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.media_rpc_unit(
                vibex_core::RemoteMediaAction::CloseSession(vibex_core::CloseMediaSessionRequest {
                    session_id,
                }),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }
}

impl vibex_backend::PdfBackend for WebRemoteBackend {
    fn open_pdf_session(
        &self,
        req: vibex_core::OpenPdfSessionRequest,
    ) -> BackendFuture<'_, vibex_core::PdfDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.pdf_rpc(
                vibex_core::RemotePdfAction::OpenSession(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn render_pdf_page(
        &self,
        req: vibex_core::RenderPdfPageRequest,
    ) -> BackendFuture<'_, vibex_core::PdfRenderedPage> {
        let this = self.clone();
        Box::pin(async move {
            this.pdf_rpc(
                vibex_core::RemotePdfAction::RenderPage(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn close_pdf_session(&self, session_id: vibex_core::PdfSessionId) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.pdf_rpc_unit(
                vibex_core::RemotePdfAction::CloseSession { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }
}

impl vibex_backend::OfficeBackend for WebRemoteBackend {
    fn open_office_session(
        &self,
        req: vibex_core::OpenOfficeSessionRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::OpenSession(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn get_office_session(
        &self,
        session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::GetSession { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn create_office_document(
        &self,
        req: vibex_core::CreateOfficeDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::CreateDocument(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn unlock_office_template(
        &self,
        req: MutationRequest<vibex_core::UnlockOfficeTemplateRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.office_mutation_rpc(
                req,
                vibex_core::RemoteOfficeAction::UnlockTemplate,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn close_office_session(
        &self,
        session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc_unit(
                vibex_core::RemoteOfficeAction::CloseSession { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn read_office_outline(
        &self,
        req: vibex_core::ReadOfficeOutlineRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeOutlinePage> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::ReadOutline(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn read_office_content(
        &self,
        req: vibex_core::OfficeReadContentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeReadContentResponse> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::ReadContent(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn read_xlsx_viewport(
        &self,
        req: vibex_core::ReadXlsxViewportRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeSheetViewport> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::ReadXlsxViewport(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn render_office_page(
        &self,
        req: vibex_core::RenderOfficePageRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeRenderedImage> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::RenderPage(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn read_office_metafile(
        &self,
        req: vibex_core::ReadOfficeMetafileRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeMetafilePayload> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::ReadMetafile(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn render_office_proposal_diff(
        &self,
        req: vibex_core::RenderOfficeProposalDiffRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeProposalDiffRender> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::RenderProposalDiff(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn diff_office_git_file(
        &self,
        req: vibex_core::DiffOfficeGitFileRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeGitDiffSummary> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::DiffGitFile(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn search_office_document(
        &self,
        req: vibex_core::SearchOfficeDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeSearchPage> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::SearchDocument(req),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn verify_office_session(
        &self,
        session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, vibex_core::OfficeVerifyReport> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::VerifySession { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn apply_office_edits(
        &self,
        req: MutationRequest<vibex_core::ApplyOfficeEditsRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeEditOutcome> {
        let this = self.clone();
        Box::pin(async move {
            this.office_mutation_rpc(
                req,
                vibex_core::RemoteOfficeAction::ApplyEdits,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn propose_office_edits(
        &self,
        req: MutationRequest<vibex_core::ProposeOfficeEditsRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeProposalSummary> {
        let this = self.clone();
        Box::pin(async move {
            this.office_mutation_rpc(
                req,
                vibex_core::RemoteOfficeAction::ProposeEdits,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn decide_office_proposal(
        &self,
        req: MutationRequest<vibex_core::DecideOfficeProposalRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.office_mutation_rpc(
                req,
                vibex_core::RemoteOfficeAction::DecideProposal,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn step_office_history(
        &self,
        req: MutationRequest<vibex_core::StepOfficeHistoryRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            this.office_mutation_rpc(
                req,
                vibex_core::RemoteOfficeAction::StepHistory,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn save_office_document(
        &self,
        req: MutationRequest<vibex_core::SaveOfficeDocumentRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeSaveReceipt> {
        let this = self.clone();
        let fallback_revision = req.expected_revision.clone();
        Box::pin(async move {
            this.office_mutation_rpc(
                req,
                move |mut payload| {
                    if payload.expected_fs_revision.is_none() {
                        payload.expected_fs_revision = fallback_revision;
                    }
                    vibex_core::RemoteOfficeAction::SaveDocument(payload)
                },
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn export_office_artifact(
        &self,
        req: vibex_core::ExportOfficeArtifactRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeExportReceipt> {
        let this = self.clone();
        Box::pin(async move {
            this.office_rpc(
                vibex_core::RemoteOfficeAction::ExportArtifact(req),
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }
}

impl vibex_backend::ComputerBackend for WebRemoteBackend {
    fn computer_availability(&self) -> BackendFuture<'_, vibex_core::ComputerAvailability> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::Availability,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn computer_driver_state(&self) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::DriverState,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn detect_computer_driver(&self) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::DetectDriver,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn check_computer_driver_update(&self) -> BackendFuture<'_, Option<String>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::CheckDriverUpdate,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn computer_driver_rollback_target(&self) -> BackendFuture<'_, Option<String>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::DriverRollbackTarget,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn install_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::InstallDriver,
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn upgrade_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::UpgradeDriver,
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn rollback_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::RollbackDriver,
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn apply_computer_settings(
        &self,
        request: MutationRequest<vibex_core::ComputerRuntimeSettingsWire>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::ApplySettings {
                    settings: request.payload,
                },
                vibex_core::RemoteTimeoutClass::LongRunning,
            )
            .await
        })
    }

    fn active_computer_session(&self) -> BackendFuture<'_, Option<vibex_core::ComputerSession>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::ActiveSession,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn computer_session_for_agent(
        &self,
        agent_session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::ComputerSessionId>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::SessionForAgent { agent_session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn latest_computer_agent_session(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::ComputerSessionId>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::LatestAgentSession,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn active_computer_agent_control_sessions(&self) -> BackendFuture<'_, Vec<VibexSessionId>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::ActiveAgentControlSessions,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn computer_session_snapshot(
        &self,
        session_id: vibex_core::ComputerSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::ComputerSession>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::SessionSnapshot { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn computer_ledger(
        &self,
        session_id: vibex_core::ComputerSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::ComputerActionRecord>> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc(
                vibex_core::RemoteComputerAction::Ledger { session_id },
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await
        })
    }

    fn stop_computer(&self, request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::Stop {
                    reason: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn pause_computer(
        &self,
        request: MutationRequest<(vibex_core::ComputerSessionId, String)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (session_id, reason) = request.payload;
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::Pause { session_id, reason },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn resume_computer(
        &self,
        request: MutationRequest<vibex_core::ComputerSessionId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::Resume {
                    session_id: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn computer_heartbeat(&self) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::Heartbeat,
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn computer_user_click(
        &self,
        request: MutationRequest<(f64, f64, String, u32)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (x, y, button, click_count) = request.payload;
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::UserClick {
                    x,
                    y,
                    button,
                    click_count,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn computer_user_scroll(
        &self,
        request: MutationRequest<(f64, f64, f64, f64)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (x, y, delta_x, delta_y) = request.payload;
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::UserScroll {
                    x,
                    y,
                    delta_x,
                    delta_y,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn computer_user_type_text(&self, request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::UserTypeText {
                    text: request.payload,
                },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn computer_user_press_key(
        &self,
        request: MutationRequest<(String, Vec<String>)>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (key, modifiers) = request.payload;
            this.computer_rpc_unit(
                vibex_core::RemoteComputerAction::UserPressKey { key, modifiers },
                vibex_core::RemoteTimeoutClass::Interactive,
            )
            .await
        })
    }

    fn subscribe_computer_frames(
        &self,
        session_id: Option<vibex_core::ComputerSessionId>,
    ) -> BackendResult<Box<dyn vibex_backend::ComputerFrameSubscription>> {
        let supported = self
            .capabilities
            .lock()
            .map(|c| c.computer.supports(BackendOperation::ComputerStream))
            .unwrap_or(false);
        if !supported {
            return Err(BackendError::unsupported(
                "computer_use_unavailable",
                "Live computer frames are unavailable on this remote runtime",
            ));
        }
        let stream_id = session_id
            .map(|id| id.as_str().to_string())
            .unwrap_or_else(|| "active".to_string());
        Ok(Box::new(RemoteComputerFrameSubscription {
            backend: Arc::new(self.clone()),
            stream_id,
            attachment_id: format!("computer-{}", vibex_core::RequestId::new().as_str()),
            attached: false,
            ended: false,
        }))
    }
}

impl TerminalBackend for WebRemoteBackend {
    fn list_terminals(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, Vec<TerminalSession>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::TerminalList(RemoteTerminalListRequest {
                auth: this.auth(),
                workspace_id,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteTerminalListResponse>(value)?.terminals)
        })
    }

    fn create_terminal(
        &self,
        request: MutationRequest<TerminalCreateRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::TerminalCreate(RemoteTerminalCreateRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteTerminalCreateResponse>(value)?.terminal)
        })
    }

    fn terminal_snapshot(&self, terminal_id: TerminalId) -> BackendFuture<'_, TerminalSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteWorkbenchRequest::TerminalSnapshot(RemoteTerminalSnapshotRequest {
                auth: this.auth(),
                terminal_id,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteTerminalSnapshotResponse>(value)?.snapshot)
        })
    }

    fn subscribe_terminal(
        &self,
        terminal_id: TerminalId,
        next_sequence: i64,
    ) -> BackendResult<Box<dyn TerminalFrameSubscription>> {
        if next_sequence < 1 {
            return Err(BackendError::failed(
                "terminal_frame_sequence_invalid",
                "terminal frame sequence must be positive",
            ));
        }
        let backend = Arc::new(self.clone());
        Ok(Box::new(RemoteTerminalSubscription {
            backend,
            terminal_id: terminal_id.clone(),
            next_sequence,
            attachment_id: format!(
                "terminal-attachment-{}-{}",
                terminal_id.as_str(),
                vibex_core::RequestId::new()
            ),
            attached: false,
            ended: false,
            buffer: TerminalBinaryBuffer::new(terminal_id, 128, next_sequence),
        }))
    }

    fn write_terminal(
        &self,
        request: MutationRequest<TerminalWriteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let bytes = request.payload.data.as_bytes();
            let snapshot = this.transport.state();
            if snapshot.state == crate::transport::RemoteConnectionState::Online
                && let Some(generation) = snapshot.session_epoch
                && generation > 0
                && !bytes.is_empty()
                && bytes.len() <= vibex_core::REMOTE_V2_MAX_BINARY_PAYLOAD_BYTES
            {
                let stream_id = request.payload.terminal_id.as_str().to_string();
                let seq_key = (stream_id.clone(), generation);
                let sequence = {
                    let mut map = this
                        .terminal_input_sequences
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if map.len() > 256 {
                        map.retain(|(_, epoch), _| *epoch == generation);
                    }
                    let entry = map.entry(seq_key.clone()).or_insert(0);
                    *entry = entry.saturating_add(1);
                    *entry
                };
                let frame = vibex_core::RemoteBinaryFrame {
                    header: vibex_core::RemoteBinaryFrameHeader {
                        protocol_version: vibex_core::RemoteProtocolVersionRange::v2().max,
                        kind: vibex_core::RemoteBinaryFrameKind::TerminalInput,
                        stream_id,
                        request_id: None,
                        generation,
                        sequence,
                        offset: 0,
                        total_size: None,
                        snapshot: false,
                        end_of_stream: false,
                        checksum_sha256: None,
                        payload_length: bytes.len() as u32,
                    },
                    payload: bytes.to_vec(),
                };
                if this.transport.send_binary(frame).await.is_ok() {
                    return Ok(());
                }
                // Roll back the unused sequence if binary delivery failed before
                // hitting the wire so a subsequent retry stays contiguous.
                if let Ok(mut map) = this.terminal_input_sequences.lock()
                    && let Some(entry) = map.get_mut(&seq_key)
                    && *entry == sequence
                {
                    *entry = entry.saturating_sub(1);
                }
            }
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::TerminalWrite(RemoteTerminalWriteRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            if decode::<RemoteTerminalWriteResponse>(value)?.written {
                Ok(())
            } else {
                Err(BackendError::failed(
                    "remote_terminal_write_failed",
                    "remote terminal did not accept input",
                ))
            }
        })
    }

    fn resize_terminal(
        &self,
        request: MutationRequest<TerminalResizeRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::TerminalResize(RemoteTerminalResizeRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<RemoteTerminalResizeResponse>(value)?.terminal)
        })
    }

    fn close_terminal(
        &self,
        request: MutationRequest<TerminalId>,
    ) -> BackendFuture<'_, TerminalSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::TerminalKill(RemoteTerminalKillRequest {
                auth: this.auth(),
                terminal_id: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteTerminalKillResponse>(value)?.terminal)
        })
    }

    fn switch_shell(
        &self,
        request: MutationRequest<vibex_core::TerminalSwitchShellRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteWorkbenchRequest::TerminalSwitchShell(
                vibex_core::RemoteTerminalSwitchShellRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Terminal,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteTerminalSwitchShellResponse>(value)?.terminal)
        })
    }
}

impl WebRemoteBackend {
    /// Runs one provider-class RPC and decodes its response.
    fn gateway_rpc<T, F>(
        &self,
        payload: vibex_core::RemoteProviderRequest,
        decode: F,
    ) -> BackendFuture<'_, T>
    where
        T: Send + 'static,
        F: FnOnce(serde_json::Value) -> Result<T, BackendError> + Send + 'static,
    {
        let this = self.clone();
        Box::pin(async move {
            let value = this
                .rpc(
                    vibex_core::RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }
}

impl ManagementBackend for WebRemoteBackend {
    fn list_agents(&self, request: AgentListRequest) -> BackendFuture<'_, AgentListResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListAgents(vibex_core::RemoteAgentListRequest {
                auth: this.auth(),
                include_disabled: request.include_disabled,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(AgentListResponse {
                agents: decode::<vibex_core::RemoteAgentListResponse>(value)?.agents,
            })
        })
    }

    fn refresh_agent_snapshot(
        &self,
        request: AgentRefreshSnapshotRequest,
    ) -> BackendFuture<'_, AgentRefreshSnapshotResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::RefreshAgentSnapshot(
                vibex_core::RemoteAgentRefreshAgentSnapshotRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRefreshAgentSnapshotResponse>(value)?.response)
        })
    }

    fn install_managed_agent(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::InstallManagedAgent(
                vibex_core::RemoteAgentInstallManagedAgentRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentInstallManagedAgentResponse>(value)?.state)
        })
    }

    fn rollback_managed_agent(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::RollbackManagedAgent(
                vibex_core::RemoteAgentRollbackManagedAgentRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRollbackManagedAgentResponse>(value)?.state)
        })
    }

    fn check_managed_agent_update(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CheckManagedAgentUpdate(
                vibex_core::RemoteAgentCheckManagedAgentUpdateRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentCheckManagedAgentUpdateResponse>(value)?.state)
        })
    }

    fn uninstall_managed_agent(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UninstallManagedAgent(
                vibex_core::RemoteAgentUninstallManagedAgentRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUninstallManagedAgentResponse>(value)?.state)
        })
    }

    fn delete_agent_auth_catalog(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DeleteAgentAuthCatalog(
                vibex_core::RemoteAgentDeleteAgentAuthCatalogRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = value;
            Ok(())
        })
    }

    fn update_agent_config(
        &self,
        request: MutationRequest<AgentUpdateConfigRequest>,
    ) -> BackendFuture<'_, AgentSnapshotEntry> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateAgentConfig(
                vibex_core::RemoteAgentUpdateConfigRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateConfigResponse>(value)?.agent)
        })
    }

    fn create_custom_agent(
        &self,
        request: MutationRequest<vibex_core::CustomAgentCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentSnapshotEntry> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateCustomAgent(
                vibex_core::RemoteCustomAgentCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteCustomAgentCreateResponse>(value)?.agent)
        })
    }

    fn delete_custom_agent(
        &self,
        request: MutationRequest<vibex_core::CustomAgentDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DeleteCustomAgent(
                vibex_core::RemoteCustomAgentDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode::<vibex_core::RemoteCustomAgentDeleteResponse>(value)?;
            Ok(())
        })
    }

    fn agent_model_provider_profile_detail(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderProfileDetailRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = RemoteProviderRequest::GetAgentModelProviderProfileDetail(
                vibex_core::RemoteAgentModelProviderProfileDetailRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderProfileDetailResponse>(value)?.profile)
        })
    }

    fn list_profiles(&self) -> BackendFuture<'_, Vec<ProviderProfileSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListProfiles(vibex_core::RemoteProviderProfileListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderProfileListResponse>(value)?.profiles)
        })
    }

    fn select_profile(
        &self,
        request: MutationRequest<ManagementProfileSelectionRequest>,
    ) -> BackendFuture<'_, ProviderProfileSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let selection_request = vibex_core::AgentModelProviderSetDefaultRequest {
                scope: request
                    .payload
                    .scope
                    .unwrap_or(vibex_core::ProviderProfileDefaultScope {
                        kind: vibex_core::ProviderDefaultScopeKind::Global,
                        project_id: None,
                        workspace_id: None,
                    }),
                agent_id: request.payload.agent_id,
                provider_profile_id: request.payload.provider_profile_id,
            };
            let payload = RemoteProviderRequest::SetAgentModelProviderDefault(
                vibex_core::RemoteAgentModelProviderDefaultRequest {
                    auth: this.auth(),
                    request: selection_request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let selection =
                decode::<vibex_core::RemoteAgentModelProviderDefaultResponse>(value)?.selection;
            let profile_id = selection.provider_profile_id.ok_or_else(|| {
                BackendError::failed(
                    "management_profile_selection_empty",
                    "provider selection returned no active profile",
                )
            })?;
            let profiles = this.list_profiles().await?;
            profiles
                .into_iter()
                .find(|profile| profile.id == profile_id)
                .ok_or_else(|| {
                    BackendError::failed(
                        "management_profile_selection_missing",
                        "the selected provider profile is no longer listed by the runtime",
                    )
                })
        })
    }

    fn model_capability_suggestion(
        &self,
        request: vibex_core::ModelCapabilitySuggestionRequest,
    ) -> BackendFuture<'_, Option<vibex_core::GatewayCapabilitySuggestion>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ModelCapabilitySuggestion(
                vibex_core::RemoteModelCapabilitySuggestionRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelCapabilitySuggestionResponse>(value)
                    .map(|response| response.suggestion)
            },
        )
    }

    fn catalog_offered_models(
        &self,
        request: vibex_core::CatalogOfferedModelsRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::CatalogOfferedModel>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::CatalogOfferedModels(
                vibex_core::RemoteCatalogOfferedModelsRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteCatalogOfferedModelsResponse>(value)
                    .map(|response| response.models)
            },
        )
    }

    fn model_canonical_ids(
        &self,
        request: vibex_core::ModelCanonicalIdsRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::ModelCanonicalId>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ModelCanonicalIds(
                vibex_core::RemoteModelCanonicalIdsRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelCanonicalIdsResponse>(value)
                    .map(|response| response.models)
            },
        )
    }

    fn model_gateway_snapshot(&self) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ModelGatewaySnapshot(
                vibex_core::RemoteModelGatewaySnapshotRequest { auth: self.auth() },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewaySnapshotResponse>(value)
                    .map(|response| response.snapshot)
            },
        )
    }

    fn update_model_gateway_settings(
        &self,
        request: MutationRequest<vibex_core::GatewaySettingsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::UpdateModelGatewaySettings(
                vibex_core::RemoteModelGatewaySettingsUpdateRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewaySnapshotResponse>(value)
                    .map(|response| response.snapshot)
            },
        )
    }

    fn add_model_provider_credential(
        &self,
        request: MutationRequest<vibex_core::AddModelProviderCredentialRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::AddModelProviderCredential(
                vibex_core::RemoteAddModelProviderCredentialRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelProviderProfileResponse>(value)
                    .map(|response| response.profile)
            },
        )
    }

    fn remove_model_provider_credential(
        &self,
        request: MutationRequest<vibex_core::RemoveModelProviderCredentialRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::RemoveModelProviderCredential(
                vibex_core::RemoteRemoveModelProviderCredentialRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelProviderProfileResponse>(value)
                    .map(|response| response.profile)
            },
        )
    }

    fn set_model_gateway_enabled(
        &self,
        enabled: bool,
    ) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::SetModelGatewayEnabled(
                vibex_core::RemoteModelGatewayEnabledRequest {
                    auth: self.auth(),
                    enabled,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewaySnapshotResponse>(value)
                    .map(|response| response.snapshot)
            },
        )
    }

    fn set_model_gateway_agent(
        &self,
        request: MutationRequest<vibex_core::GatewayAgentUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::GatewaySnapshot> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::SetModelGatewayAgent(
                vibex_core::RemoteModelGatewayAgentUpdateRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewaySnapshotResponse>(value)
                    .map(|response| response.snapshot)
            },
        )
    }

    fn answer_model_gateway_failover(
        &self,
        prompt_id: vibex_core::RequestId,
        answer: vibex_core::GatewayFailoverAnswer,
    ) -> BackendFuture<'_, bool> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::AnswerModelGatewayFailover(
                vibex_core::RemoteModelGatewayFailoverAnswerRequest {
                    auth: self.auth(),
                    prompt_id,
                    answer,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewayFailoverAnswerResponse>(value)
                    .map(|response| response.answered)
            },
        )
    }

    fn model_gateway_requests(
        &self,
        query: vibex_core::GatewayRequestQuery,
    ) -> BackendFuture<'_, Vec<vibex_core::GatewayRequestSummary>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ListModelGatewayRequests(
                vibex_core::RemoteModelGatewayRequestListRequest {
                    auth: self.auth(),
                    query,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewayRequestListResponse>(value)
                    .map(|response| response.requests)
            },
        )
    }

    fn delete_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::ModelProviderProfileId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DeleteModelProviderProfile(
                vibex_core::RemoteModelProviderProfileDeleteRequest {
                    auth: this.auth(),
                    profile_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteModelProviderProfileDeleteResponse>(value)?;
            Ok(())
        })
    }

    fn model_gateway_inflight(&self) -> BackendFuture<'_, Vec<vibex_core::GatewayInflight>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ModelGatewayInflight(
                vibex_core::RemoteModelGatewayInflightRequest { auth: self.auth() },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewayInflightResponse>(value)
                    .map(|response| response.inflight)
            },
        )
    }

    fn helper_complete(
        &self,
        request: vibex_core::HelperCompletionRequest,
    ) -> BackendFuture<'_, vibex_core::HelperCompletion> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::HelperComplete(vibex_core::RemoteHelperCompleteRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteHelperCompleteResponse>(value)?.completion)
        })
    }

    fn speech_status(&self) -> BackendFuture<'_, vibex_core::DesktopSpeechStatus> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::SpeechStatus(vibex_core::RemoteSpeechStatusRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteSpeechStatusResponse>(value)?.status)
        })
    }

    fn prepare_speech(&self) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::PrepareSpeech(vibex_core::RemotePrepareSpeechRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Interactive,
                )
                .await?;
            Ok(decode::<vibex_core::RemotePrepareSpeechResponse>(value)?.ready)
        })
    }

    fn transcribe_audio(
        &self,
        request: vibex_core::TranscribeAudioRequest,
    ) -> BackendFuture<'_, vibex_core::TranscribeAudioResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::TranscribeAudio(vibex_core::RemoteTranscribeAudioRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteTranscribeAudioResponse>(value)?.result)
        })
    }

    fn clear_model_gateway_requests(&self) -> BackendFuture<'_, usize> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ClearModelGatewayRequests(
                vibex_core::RemoteModelGatewayClearRequest { auth: self.auth() },
            ),
            |value| {
                decode::<vibex_core::RemoteModelGatewayClearResponse>(value)
                    .map(|response| response.cleared)
            },
        )
    }

    fn operator_status(&self) -> BackendFuture<'_, vibex_core::OperatorStatusSnapshot> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::OperatorStatus(
                vibex_core::RemoteOperatorStatusRequest { auth: self.auth() },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorStatusResponse>(value)
                    .map(|response| response.status)
            },
        )
    }

    fn update_operator_config(
        &self,
        request: MutationRequest<vibex_core::OperatorConfig>,
    ) -> BackendFuture<'_, vibex_core::OperatorStatusSnapshot> {
        let config = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::UpdateOperatorConfig(
                vibex_core::RemoteOperatorConfigUpdateRequest {
                    auth: self.auth(),
                    config,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorStatusResponse>(value)
                    .map(|response| response.status)
            },
        )
    }

    fn list_operator_principals(&self) -> BackendFuture<'_, Vec<vibex_core::OperatorPrincipal>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ListOperatorPrincipals(
                vibex_core::RemoteOperatorPrincipalListRequest { auth: self.auth() },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorPrincipalListResponse>(value)
                    .map(|response| response.principals)
            },
        )
    }

    fn issue_operator_token(
        &self,
        request: MutationRequest<vibex_core::OperatorIssueTokenRequest>,
    ) -> BackendFuture<'_, vibex_core::OperatorIssuedToken> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::IssueOperatorToken(
                vibex_core::RemoteOperatorIssueTokenRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorIssuedTokenResponse>(value)
                    .map(|response| response.issued)
            },
        )
    }

    fn rotate_operator_token(
        &self,
        request: MutationRequest<vibex_core::OperatorRotateTokenRequest>,
    ) -> BackendFuture<'_, vibex_core::OperatorIssuedToken> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::RotateOperatorToken(
                vibex_core::RemoteOperatorRotateTokenRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorIssuedTokenResponse>(value)
                    .map(|response| response.issued)
            },
        )
    }

    fn update_operator_principal(
        &self,
        request: MutationRequest<vibex_core::OperatorUpdatePrincipalRequest>,
    ) -> BackendFuture<'_, vibex_core::OperatorPrincipal> {
        let request = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::UpdateOperatorPrincipal(
                vibex_core::RemoteOperatorUpdatePrincipalRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorPrincipalResponse>(value)
                    .map(|response| response.principal)
            },
        )
    }

    fn revoke_operator_principal(
        &self,
        request: MutationRequest<vibex_core::OperatorPrincipalId>,
    ) -> BackendFuture<'_, vibex_core::OperatorPrincipal> {
        let principal_id = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::RevokeOperatorPrincipal(
                vibex_core::RemoteOperatorRevokePrincipalRequest {
                    auth: self.auth(),
                    principal_id,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorRevokePrincipalResponse>(value)
                    .map(|response| response.principal)
            },
        )
    }

    fn delete_operator_principal(
        &self,
        request: MutationRequest<vibex_core::OperatorPrincipalId>,
    ) -> BackendFuture<'_, vibex_core::OperatorPrincipal> {
        let principal_id = request.payload;
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::DeleteOperatorPrincipal(
                vibex_core::RemoteOperatorDeletePrincipalRequest {
                    auth: self.auth(),
                    principal_id,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorDeletePrincipalResponse>(value)
                    .map(|response| response.principal)
            },
        )
    }

    fn reveal_operator_token_secret(
        &self,
        principal_id: vibex_core::OperatorPrincipalId,
    ) -> BackendFuture<'_, vibex_core::OperatorTokenSecret> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::RevealOperatorTokenSecret(
                vibex_core::RemoteOperatorRevealTokenSecretRequest {
                    auth: self.auth(),
                    principal_id,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorRevealTokenSecretResponse>(value)
                    .map(|response| response.token)
            },
        )
    }

    fn list_operator_audit(
        &self,
        request: vibex_core::OperatorAuditListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::OperatorAuditRecord>> {
        self.gateway_rpc(
            vibex_core::RemoteProviderRequest::ListOperatorAudit(
                vibex_core::RemoteOperatorAuditListRequest {
                    auth: self.auth(),
                    request,
                },
            ),
            |value| {
                decode::<vibex_core::RemoteOperatorAuditListResponse>(value)
                    .map(|response| response.records)
            },
        )
    }

    fn list_model_provider_profiles(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ModelProviderProfile>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListModelProviderProfiles(
                vibex_core::RemoteModelProviderProfileListRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderProfileListResponse>(value)?.profiles)
        })
    }

    fn list_model_routes(&self) -> BackendFuture<'_, Vec<vibex_core::ModelRoute>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListModelRoutes(vibex_core::RemoteModelRouteListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelRouteListResponse>(value)?.routes)
        })
    }

    fn list_all_agent_model_route_bindings(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentModelRouteBinding>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListAllAgentModelRouteBindings(
                vibex_core::RemoteAgentModelRouteBindingListRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelRouteBindingListResponse>(value)?.bindings)
        })
    }

    fn create_model_route(
        &self,
        request: MutationRequest<vibex_core::ModelRoute>,
    ) -> BackendFuture<'_, vibex_core::ModelRoute> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateModelRoute(
                vibex_core::RemoteModelRouteCreateRequest {
                    auth: this.auth(),
                    route: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelRouteResponse>(value)?.route)
        })
    }

    fn update_model_route(
        &self,
        request: MutationRequest<vibex_core::ModelRouteUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelRoute> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateModelRoute(
                vibex_core::RemoteModelRouteUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelRouteResponse>(value)?.route)
        })
    }

    fn delete_model_route(
        &self,
        request: MutationRequest<vibex_core::ModelRouteDeleteRequest>,
    ) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DeleteModelRoute(
                vibex_core::RemoteModelRouteDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelRouteDeleteResponse>(value)?.deleted)
        })
    }

    fn bind_agent_model_route(
        &self,
        request: MutationRequest<vibex_core::AgentModelRouteBindRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelRouteBinding> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::BindAgentModelRoute(
                vibex_core::RemoteAgentModelRouteBindRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelRouteBindResponse>(value)?.binding)
        })
    }

    fn unbind_agent_model_route(
        &self,
        request: MutationRequest<vibex_core::AgentModelRouteUnbindRequest>,
    ) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UnbindAgentModelRoute(
                vibex_core::RemoteAgentModelRouteUnbindRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelRouteUnbindResponse>(value)?.removed)
        })
    }

    fn set_agent_default_model_route(
        &self,
        request: MutationRequest<vibex_core::AgentModelRouteDefaultRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetAgentDefaultModelRoute(
                vibex_core::RemoteAgentModelRouteDefaultRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteAgentModelRouteDefaultResponse>(value)?;
            Ok(())
        })
    }

    fn get_agent_model_source_default(
        &self,
        request: vibex_core::AgentModelSourceDefaultRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelSourceDefault> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetAgentModelSourceDefault(
                vibex_core::RemoteAgentModelSourceDefaultRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelSourceDefaultResponse>(value)?.default_source)
        })
    }

    fn set_agent_model_source_default(
        &self,
        request: MutationRequest<vibex_core::SetAgentModelSourceDefaultRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelSourceDefault> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetAgentModelSourceDefault(
                vibex_core::RemoteSetAgentModelSourceDefaultRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelSourceDefaultResponse>(value)?.default_source)
        })
    }

    fn clear_agent_model_source_default(
        &self,
        request: MutationRequest<vibex_core::ClearAgentModelSourceDefaultRequest>,
    ) -> BackendFuture<'_, bool> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::ClearAgentModelSourceDefault(
                vibex_core::RemoteClearAgentModelSourceDefaultRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteClearAgentModelSourceDefaultResponse>(value)?.cleared)
        })
    }

    fn create_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::ModelProviderProfileCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateModelProviderProfile(
                vibex_core::RemoteModelProviderProfileCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderProfileResponse>(value)?.profile)
        })
    }

    fn update_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::ModelProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateModelProviderProfile(
                vibex_core::RemoteModelProviderProfileUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderProfileResponse>(value)?.profile)
        })
    }

    fn list_agent_runtime_profiles(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentRuntimeProfile>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListAgentRuntimeProfiles(
                vibex_core::RemoteAgentRuntimeProfileListRequest {
                    auth: this.auth(),
                    agent_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProfileListResponse>(value)?.profiles)
        })
    }

    fn create_agent_runtime_profile(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProfileCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateAgentRuntimeProfile(
                vibex_core::RemoteAgentRuntimeProfileCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProfileResponse>(value)?.profile)
        })
    }

    fn update_agent_runtime_profile(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProfileUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateAgentRuntimeProfile(
                vibex_core::RemoteAgentRuntimeProfileUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProfileResponse>(value)?.profile)
        })
    }

    fn list_agent_model_provider_bindings(
        &self,
        request: vibex_core::AgentModelProviderBindingListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentModelProviderBinding>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListAgentModelProviderBindings(
                vibex_core::RemoteAgentModelProviderBindingListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderBindingListResponse>(value)?.bindings)
        })
    }

    fn create_agent_model_provider_binding(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderBindingCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderBinding> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateAgentModelProviderBinding(
                vibex_core::RemoteAgentModelProviderBindingCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderBindingResponse>(value)?.binding)
        })
    }

    fn update_agent_model_provider_binding(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderBindingUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderBinding> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateAgentModelProviderBinding(
                vibex_core::RemoteAgentModelProviderBindingUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderBindingResponse>(value)?.binding)
        })
    }

    fn agent_provider_projection_capability(
        &self,
        request: vibex_core::AgentProviderProjectionCapabilityRequest,
    ) -> BackendFuture<'_, vibex_core::AgentProviderProjectionCapability> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ProjectionCapability(
                vibex_core::RemoteAgentProjectionCapabilityRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentProjectionCapabilityResponse>(value)?.capability)
        })
    }

    fn preview_agent_provider_projection(
        &self,
        request: vibex_core::AgentProviderProjectionPreviewRequest,
    ) -> BackendFuture<'_, vibex_core::AgentProviderProjectionPreview> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ProjectionPreview(
                vibex_core::RemoteAgentProjectionPreviewRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentProjectionPreviewResponse>(value)?.preview)
        })
    }

    fn start_agent_runtime_probe(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProbeStartRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProbeRecord> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::StartRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeStartRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProbeStartResponse>(value)?.probe)
        })
    }

    fn get_agent_runtime_probe(
        &self,
        probe_id: vibex_core::AgentRuntimeProbeId,
    ) -> BackendFuture<'_, Option<vibex_core::AgentRuntimeProbeRecord>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeGetRequest {
                    auth: this.auth(),
                    probe_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProbeGetResponse>(value)?.probe)
        })
    }

    fn list_agent_runtime_probes(
        &self,
        request: vibex_core::AgentRuntimeProbeListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentRuntimeProbeRecord>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListRuntimeProbes(
                vibex_core::RemoteAgentRuntimeProbeListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProbeListResponse>(value)?.probes)
        })
    }

    fn cancel_agent_runtime_probe(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProbeCancelRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProbeRecord> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CancelRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeCancelRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, None, None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentRuntimeProbeCancelResponse>(value)?.probe)
        })
    }

    fn mutate_provider_credential_secret(
        &self,
        request: MutationRequest<vibex_core::ProviderCredentialSecretMutationRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::MutateProviderCredentialSecret(
                vibex_core::RemoteProviderCredentialSecretMutationRequest::from_request(
                    this.auth(),
                    request.payload,
                ),
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderProfileResponse>(value)?.profile)
        })
    }

    fn get_model_provider_credential_secret(
        &self,
        request: vibex_core::ModelProviderCredentialSecretRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderCredentialSecretResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetProviderCredentialSecret(
                vibex_core::RemoteProviderCredentialSecretGetRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderCredentialSecretGetResponse>(value)?.response)
        })
    }

    fn health_summaries(&self) -> BackendFuture<'_, Vec<ProviderHealthSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListHealthSummaries(
                RemoteProviderHealthSummaryListRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteProviderHealthSummaryListResponse>(value)?.summaries)
        })
    }

    fn run_health_probes(
        &self,
        request: MutationRequest<ProviderRunHealthProbesRequest>,
    ) -> BackendFuture<'_, ProviderRunHealthProbesResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::RunHealthProbes(RemoteProviderRunHealthProbesRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<RemoteProviderRunHealthProbesResponse>(value)?.result)
        })
    }

    fn mutate_agent_model_provider_profile_secret(
        &self,
        request: MutationRequest<AgentModelProviderProfileSecretValueUpdateRequest>,
    ) -> BackendFuture<'_, AgentModelProviderProfileSecretValueResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::MutateAgentModelProviderProfileSecret(
                vibex_core::RemoteAgentModelProviderProfileSecretMutationRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(
                decode::<vibex_core::RemoteAgentModelProviderProfileSecretMutationResponse>(value)?
                    .response,
            )
        })
    }

    fn get_agent_model_provider_profile_secret_value(
        &self,
        request: AgentModelProviderProfileSecretValueRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileSecretValueResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetAgentModelProviderProfileSecret(
                vibex_core::RemoteAgentModelProviderProfileSecretGetRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(
                decode::<vibex_core::RemoteAgentModelProviderProfileSecretGetResponse>(value)?
                    .response,
            )
        })
    }

    fn create_agent_model_provider_profile(
        &self,
        request: MutationRequest<AgentModelProviderProfileCreateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateAgentModelProviderProfile(
                vibex_core::RemoteAgentModelProviderProfileCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderProfileCreateResponse>(value)?.profile)
        })
    }

    fn update_agent_model_provider_profile(
        &self,
        request: MutationRequest<AgentModelProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateAgentModelProviderProfile(
                vibex_core::RemoteAgentModelProviderProfileUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderProfileUpdateResponse>(value)?.profile)
        })
    }

    fn delete_agent_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderProfileDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DeleteAgentModelProviderProfile(
                vibex_core::RemoteAgentModelProviderProfileDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            this.rpc(
                RemoteOperationKind::ProviderSettings,
                payload,
                Some(request.request_id),
                Some((&key, request.expected_revision.as_deref(), None)),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
            Ok(())
        })
    }

    fn bind_agent_model_provider(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderBindRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::BindAgentModelProvider(
                vibex_core::RemoteAgentModelProviderBindRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderBindResponse>(value)?.profile)
        })
    }

    fn agent_model_provider_display_order(
        &self,
        request: vibex_core::AgentModelProviderDisplayOrderListRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderDisplayOrderListResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetAgentModelProviderDisplayOrder(
                vibex_core::RemoteAgentModelProviderDisplayOrderGetRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderDisplayOrderGetResponse>(value)?.order)
        })
    }

    fn set_agent_model_provider_display_order(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderDisplayOrderSetRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderDisplayOrderSetResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetAgentModelProviderDisplayOrder(
                vibex_core::RemoteAgentModelProviderDisplayOrderSetRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderDisplayOrderSetResponse>(value)?.order)
        })
    }

    fn test_agent_model_provider_profile(
        &self,
        request: vibex_core::AgentModelProviderProfileTestRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderProfileTestResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::TestAgentModelProviderProfile(
                vibex_core::RemoteAgentModelProviderProfileTestRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentModelProviderProfileTestResponse>(value)?.result)
        })
    }

    fn fetch_agent_model_provider_profile_models(
        &self,
        request: vibex_core::AgentModelProviderProfileFetchModelsRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderProfileFetchModelsResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::FetchAgentModelProviderProfileModels(
                vibex_core::RemoteAgentModelProviderProfileFetchModelsRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(
                decode::<vibex_core::RemoteAgentModelProviderProfileFetchModelsResponse>(value)?
                    .response,
            )
        })
    }

    fn model_catalog_status(&self) -> BackendFuture<'_, vibex_core::ModelCatalogStatus> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ModelCatalogStatus(
                vibex_core::RemoteModelCatalogStatusRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelCatalogStatusResponse>(value)?.status)
        })
    }

    fn refresh_model_catalog(&self) -> BackendFuture<'_, vibex_core::ModelCatalogStatus> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::RefreshModelCatalog(
                vibex_core::RemoteModelCatalogStatusRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelCatalogStatusResponse>(value)?.status)
        })
    }

    fn test_model_provider_credential(
        &self,
        request: vibex_core::ModelProviderKeyTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::TestModelProviderCredential(
                vibex_core::RemoteModelProviderKeyTestRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderKeyTestResponse>(value)?.result)
        })
    }

    fn test_model_provider_proxy(
        &self,
        request: vibex_core::ModelProviderProxyTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::TestModelProviderProxy(
                vibex_core::RemoteModelProviderProxyTestRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderTestResponse>(value)?.result)
        })
    }

    fn probe_model_provider_endpoints(
        &self,
        request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderEndpointProbeResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ProbeModelProviderEndpoints(
                vibex_core::RemoteModelProviderEndpointProbeRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderEndpointProbeResponse>(value)?.response)
        })
    }

    fn fetch_model_provider_profile_models(
        &self,
        request: vibex_core::ModelProviderFetchModelsRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderFetchModelsResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::FetchModelProviderProfileModels(
                vibex_core::RemoteModelProviderFetchModelsRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderFetchModelsResponse>(value)?.response)
        })
    }

    fn test_model_provider_profile(
        &self,
        request: vibex_core::ModelProviderTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::TestModelProviderProfile(
                vibex_core::RemoteModelProviderTestRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteModelProviderTestResponse>(value)?.result)
        })
    }

    fn fetch_agent_model_provider_draft_models(
        &self,
        request: vibex_core::AgentModelProviderDraftFetchModelsRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderDraftFetchModelsResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::FetchAgentModelProviderDraftModels(
                vibex_core::RemoteAgentModelProviderDraftFetchModelsRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(
                decode::<vibex_core::RemoteAgentModelProviderDraftFetchModelsResponse>(value)?
                    .response,
            )
        })
    }

    fn capability_summaries(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ProviderCapabilitySummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListCapabilitySummaries(
                vibex_core::RemoteProviderCapabilitySummaryListRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderCapabilitySummaryListResponse>(value)?.summaries)
        })
    }

    fn run_capability_probes(
        &self,
        request: MutationRequest<vibex_core::ProviderRunCapabilityProbesRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderRunCapabilityProbesResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::RunCapabilityProbes(
                vibex_core::RemoteProviderRunCapabilityProbesRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderRunCapabilityProbesResponse>(value)?.result)
        })
    }

    fn mcp_servers(&self) -> BackendFuture<'_, Vec<vibex_core::McpServer>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListMcpServers(vibex_core::RemoteProviderMcpListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpListResponse>(value)?.servers)
        })
    }

    fn create_mcp_server(
        &self,
        request: MutationRequest<vibex_core::McpServerCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::McpServer> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateMcpServer(
                vibex_core::RemoteProviderMcpCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpMutationResponse>(value)?.server)
        })
    }

    fn update_mcp_server(
        &self,
        request: MutationRequest<vibex_core::McpServerUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::McpServer> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateMcpServer(
                vibex_core::RemoteProviderMcpUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpMutationResponse>(value)?.server)
        })
    }

    fn delete_mcp_server(
        &self,
        request: MutationRequest<vibex_core::McpServerDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DeleteMcpServer(
                vibex_core::RemoteProviderMcpDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            this.rpc(
                RemoteOperationKind::ProviderSettings,
                payload,
                Some(request.request_id),
                Some((&key, request.expected_revision.as_deref(), None)),
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
            Ok(())
        })
    }

    fn set_mcp_server_agent_matrix(
        &self,
        request: MutationRequest<vibex_core::McpServerSetAgentMatrixRequest>,
    ) -> BackendFuture<'_, vibex_core::McpServer> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetMcpServerAgentMatrix(
                vibex_core::RemoteProviderMcpAgentMatrixSetRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpMutationResponse>(value)?.server)
        })
    }

    fn mcp_server_agent_matrix(
        &self,
        request: vibex_core::McpServerAgentMatrixListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::McpServerAgentMatrix>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListMcpServerAgentMatrix(
                vibex_core::RemoteProviderMcpAgentMatrixListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpAgentMatrixListResponse>(value)?.matrix)
        })
    }

    fn discover_mcp_sources(
        &self,
        request: vibex_core::McpServerDiscoverRequest,
    ) -> BackendFuture<'_, vibex_core::McpServerDiscoveryResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::DiscoverMcpSources(
                vibex_core::RemoteProviderMcpDiscoverRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpDiscoverResponse>(value)?.discovery)
        })
    }

    fn import_mcp_servers(
        &self,
        request: MutationRequest<vibex_core::McpServerImportRequest>,
    ) -> BackendFuture<'_, vibex_core::McpServerImportResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::ImportMcpServers(
                vibex_core::RemoteProviderMcpImportRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpImportResponse>(value)?.result)
        })
    }

    fn validate_mcp_server(
        &self,
        request: vibex_core::McpServerValidateRequest,
    ) -> BackendFuture<'_, vibex_core::McpServerValidationResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ValidateMcpServer(
                vibex_core::RemoteProviderMcpValidateRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpValidateResponse>(value)?.result)
        })
    }

    fn search_mcp_market(
        &self,
        request: vibex_core::McpMarketSearchRequest,
    ) -> BackendFuture<'_, vibex_core::McpMarketSearchResponse> {
        let this = self.clone();
        Box::pin(async move {
            let plan = vibex_core::plan_mcp_market_query(request.query.as_deref());
            // Even an older remote runtime cannot match an unmappable
            // non-ASCII query against the ASCII-only official registry.
            if plan.is_search && plan.upstream_queries.is_empty() {
                return Ok(vibex_core::McpMarketSearchResponse {
                    entries: Vec::new(),
                    has_more: false,
                    next_cursor: None,
                    total_matches: 0,
                    total_is_exact: true,
                    effective_queries: Vec::new(),
                    search_notice: plan.notice,
                });
            }

            let legacy_known = this.legacy_mcp_market_search.load(Ordering::Relaxed);
            if !legacy_known || !plan.rewritten {
                let mut response = this.search_mcp_market_rpc(request.clone()).await?;
                if plan.notice.is_none()
                    || response.search_notice.is_some()
                    || !response.effective_queries.is_empty()
                {
                    return Ok(response);
                }
                // Remote runtime omitted `search_notice` for a short or
                // non-ASCII query, indicating a legacy server build.
                this.legacy_mcp_market_search.store(true, Ordering::Relaxed);
                if !plan.rewritten {
                    response.search_notice = plan.notice;
                    return Ok(response);
                }
            }

            this.search_mcp_market_expanded_legacy(&request, &plan)
                .await
        })
    }

    fn mcp_market_icon(&self, entry_id: String) -> BackendFuture<'_, vibex_core::McpMarketIcon> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::McpMarketIcon(
                vibex_core::RemoteProviderMcpMarketIconRequest {
                    auth: this.auth(),
                    entry_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpMarketIconResponse>(value)?.result)
        })
    }

    fn install_mcp_market_entry(
        &self,
        request: MutationRequest<vibex_core::McpMarketInstallRequest>,
    ) -> BackendFuture<'_, vibex_core::McpMarketInstallResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::McpMarketInstall(
                vibex_core::RemoteProviderMcpMarketInstallRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMcpMarketInstallResponse>(value)?.result)
        })
    }

    fn skills(&self) -> BackendFuture<'_, Vec<vibex_core::Skill>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::SkillList(vibex_core::RemoteProviderSkillListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillListResponse>(value)?.skills)
        })
    }

    fn create_skill(
        &self,
        request: MutationRequest<vibex_core::SkillCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::Skill> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::SkillCreate(vibex_core::RemoteProviderSkillCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillCreateResponse>(value)?.skill)
        })
    }

    fn update_skill(
        &self,
        request: MutationRequest<vibex_core::SkillUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::Skill> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::SkillUpdate(vibex_core::RemoteProviderSkillUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillUpdateResponse>(value)?.skill)
        })
    }

    fn delete_skill(
        &self,
        request: MutationRequest<vibex_core::SkillDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::SkillDelete(vibex_core::RemoteProviderSkillDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = value;
            Ok(())
        })
    }

    fn set_skill_agent_matrix(
        &self,
        request: MutationRequest<vibex_core::SkillSetAgentMatrixRequest>,
    ) -> BackendFuture<'_, vibex_core::Skill> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SkillAgentMatrixSet(
                vibex_core::RemoteProviderSkillAgentMatrixSetRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillAgentMatrixSetResponse>(value)?.skill)
        })
    }

    fn skill_agent_matrix(
        &self,
        request: vibex_core::SkillAgentMatrixListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::SkillAgentMatrix>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::SkillAgentMatrixList(
                vibex_core::RemoteProviderSkillAgentMatrixListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillAgentMatrixListResponse>(value)?.matrix)
        })
    }

    fn discover_skill_sources(
        &self,
        request: vibex_core::SkillDiscoverRequest,
    ) -> BackendFuture<'_, vibex_core::SkillDiscoveryResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::SkillDiscover(
                vibex_core::RemoteProviderSkillDiscoverRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillDiscoverResponse>(value)?.discovery)
        })
    }

    fn import_skills(
        &self,
        request: MutationRequest<vibex_core::SkillImportRequest>,
    ) -> BackendFuture<'_, vibex_core::SkillImportResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::SkillImport(vibex_core::RemoteProviderSkillImportRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillImportResponse>(value)?.result)
        })
    }

    fn validate_skill(
        &self,
        request: vibex_core::SkillValidateRequest,
    ) -> BackendFuture<'_, vibex_core::SkillValidationResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::SkillValidate(
                vibex_core::RemoteProviderSkillValidateRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillValidateResponse>(value)?.result)
        })
    }

    fn search_skill_market(
        &self,
        request: vibex_core::SkillMarketSearchRequest,
    ) -> BackendFuture<'_, vibex_core::SkillMarketSearchResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::SkillMarketSearch(
                vibex_core::RemoteProviderSkillMarketSearchRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillMarketSearchResponse>(value)?.result)
        })
    }

    fn market_asset(&self, icon_url: String) -> BackendFuture<'_, vibex_core::MarketIcon> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::MarketAsset(vibex_core::RemoteProviderMarketAssetRequest {
                    auth: this.auth(),
                    icon_url,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderMarketAssetResponse>(value)?.result)
        })
    }

    fn skill_market_summaries(
        &self,
        request: vibex_core::SkillMarketSummaryRequest,
    ) -> BackendFuture<'_, vibex_core::SkillMarketSummaryResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::SkillMarketSummary(
                vibex_core::RemoteProviderSkillMarketSummaryRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillMarketSummaryResponse>(value)?.result)
        })
    }

    fn skill_market_document(
        &self,
        request: vibex_core::SkillMarketDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::SkillMarketDocument> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::SkillMarketDocument(
                vibex_core::RemoteProviderSkillMarketDocumentRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillMarketDocumentResponse>(value)?.document)
        })
    }

    fn install_skill_market_entry(
        &self,
        request: MutationRequest<vibex_core::SkillMarketInstallRequest>,
    ) -> BackendFuture<'_, vibex_core::SkillMarketInstallResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SkillMarketInstall(
                vibex_core::RemoteProviderSkillMarketInstallRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderSkillMarketInstallResponse>(value)?.result)
        })
    }

    fn prompts(&self) -> BackendFuture<'_, Vec<vibex_core::Prompt>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::PromptList(vibex_core::RemoteProviderPromptListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPromptListResponse>(value)?.prompts)
        })
    }

    fn create_prompt(
        &self,
        request: MutationRequest<vibex_core::PromptCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::Prompt> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::PromptCreate(
                vibex_core::RemoteProviderPromptCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPromptCreateResponse>(value)?.prompt)
        })
    }

    fn update_prompt(
        &self,
        request: MutationRequest<vibex_core::PromptUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::Prompt> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::PromptUpdate(
                vibex_core::RemoteProviderPromptUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPromptUpdateResponse>(value)?.prompt)
        })
    }

    fn delete_prompt(
        &self,
        request: MutationRequest<vibex_core::PromptDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::PromptDelete(
                vibex_core::RemoteProviderPromptDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = value;
            Ok(())
        })
    }

    fn validate_prompt(
        &self,
        request: vibex_core::PromptValidateRequest,
    ) -> BackendFuture<'_, vibex_core::PromptValidationResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::PromptValidate(
                vibex_core::RemoteProviderPromptValidateRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPromptValidateResponse>(value)?.result)
        })
    }

    fn record_prompt_usage(
        &self,
        request: MutationRequest<vibex_core::PromptUsageRecordRequest>,
    ) -> BackendFuture<'_, vibex_core::PromptUsage> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::PromptRecordUsage(
                vibex_core::RemoteProviderPromptRecordUsageRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPromptRecordUsageResponse>(value)?.usage)
        })
    }

    fn hooks(&self) -> BackendFuture<'_, Vec<vibex_core::Hook>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::HookList(vibex_core::RemoteProviderHookListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderHookListResponse>(value)?.hooks)
        })
    }

    fn create_hook(
        &self,
        request: MutationRequest<vibex_core::HookCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::Hook> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::HookCreate(vibex_core::RemoteProviderHookCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderHookCreateResponse>(value)?.hook)
        })
    }

    fn update_hook(
        &self,
        request: MutationRequest<vibex_core::HookUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::Hook> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::HookUpdate(vibex_core::RemoteProviderHookUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderHookUpdateResponse>(value)?.hook)
        })
    }

    fn delete_hook(
        &self,
        request: MutationRequest<vibex_core::HookDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::HookDelete(vibex_core::RemoteProviderHookDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = value;
            Ok(())
        })
    }

    fn preview_hook_install(
        &self,
        request: vibex_core::HookInstallPreviewRequest,
    ) -> BackendFuture<'_, vibex_core::HookInstallPreview> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::HookPreviewInstall(
                vibex_core::RemoteProviderHookPreviewInstallRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderHookPreviewInstallResponse>(value)?.preview)
        })
    }

    fn scheduled_tasks(
        &self,
        request: ScheduledTaskListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::ScheduledTask>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                vibex_core::RemoteScheduledRequest::List(vibex_core::RemoteScheduledListRequest {
                    auth: this.auth(),
                    request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledListResponse>(value)?.tasks)
        })
    }

    fn create_scheduled_task(
        &self,
        request: MutationRequest<ScheduledTaskCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteScheduledRequest::Create(
                vibex_core::RemoteScheduledCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledTaskResponse>(value)?.task)
        })
    }

    fn update_scheduled_task(
        &self,
        request: MutationRequest<ScheduledTaskUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteScheduledRequest::Update(
                vibex_core::RemoteScheduledUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledTaskResponse>(value)?.task)
        })
    }

    fn set_scheduled_task_status(
        &self,
        task_id: ScheduledTaskId,
        paused: bool,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteScheduledRequest::SetStatus(
                vibex_core::RemoteScheduledSetStatusRequest {
                    auth: this.auth(),
                    task_id,
                    paused,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledTaskResponse>(value)?.task)
        })
    }

    fn delete_scheduled_task(&self, task_id: ScheduledTaskId) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteScheduledRequest::Delete(
                vibex_core::RemoteScheduledDeleteRequest {
                    auth: this.auth(),
                    task_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = value;
            Ok(())
        })
    }

    fn scheduled_task_runs(
        &self,
        request: ScheduledTaskRunListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskRun>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteScheduledRequest::ListRuns(
                vibex_core::RemoteScheduledRunListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledRunListResponse>(value)?.runs)
        })
    }

    fn scheduled_task_attention(
        &self,
        request: ScheduledTaskAttentionListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskAttentionSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteScheduledRequest::ListAttention(
                vibex_core::RemoteScheduledAttentionListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledAttentionListResponse>(value)?.attention)
        })
    }

    fn scheduled_task_audit(
        &self,
        request: ScheduledTaskAuditListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskAuditRecord>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteScheduledRequest::ListAudit(
                vibex_core::RemoteScheduledAuditListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledAuditListResponse>(value)?.audit)
        })
    }

    fn claim_due_scheduled_task(
        &self,
        task_id: ScheduledTaskId,
        now_ms: i64,
    ) -> BackendFuture<'_, Option<ScheduledTaskRun>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteScheduledRequest::ClaimDue(
                vibex_core::RemoteScheduledClaimDueRequest {
                    auth: this.auth(),
                    task_id,
                    now_ms,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ScheduledTasks,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteScheduledClaimDueResponse>(value)?.run)
        })
    }

    fn automation_graphs(
        &self,
        request: AutomationGraphListRequest,
    ) -> BackendFuture<'_, Vec<AutomationGraph>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteAutomationRequest::ListGraphs(
                vibex_core::RemoteAutomationGraphListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationGraphListResponse>(value)?.graphs)
        })
    }

    fn create_automation_graph(
        &self,
        request: MutationRequest<AutomationGraphCreateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteAutomationRequest::CreateGraph(
                vibex_core::RemoteAutomationGraphCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationGraphResponse>(value)?.graph)
        })
    }

    fn update_automation_graph(
        &self,
        request: MutationRequest<AutomationGraphUpdateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteAutomationRequest::UpdateGraph(
                vibex_core::RemoteAutomationGraphUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationGraphResponse>(value)?.graph)
        })
    }

    fn replace_automation_definition(
        &self,
        request: MutationRequest<AutomationGraphDefinitionUpdateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteAutomationRequest::ReplaceDefinition(
                vibex_core::RemoteAutomationDefinitionUpdateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationGraphResponse>(value)?.graph)
        })
    }

    fn set_automation_graph_status(
        &self,
        graph_id: AutomationGraphId,
        status: AutomationGraphStatus,
    ) -> BackendFuture<'_, AutomationGraph> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteAutomationRequest::SetStatus(
                vibex_core::RemoteAutomationSetStatusRequest {
                    auth: this.auth(),
                    graph_id,
                    status,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationGraphResponse>(value)?.graph)
        })
    }

    fn archive_automation_graph(
        &self,
        graph_id: AutomationGraphId,
    ) -> BackendFuture<'_, AutomationGraph> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteAutomationRequest::ArchiveGraph(
                vibex_core::RemoteAutomationArchiveRequest {
                    auth: this.auth(),
                    graph_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationGraphResponse>(value)?.graph)
        })
    }

    fn automation_runs(
        &self,
        request: AutomationRunListRequest,
    ) -> BackendFuture<'_, Vec<AutomationRun>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteAutomationRequest::ListRuns(
                vibex_core::RemoteAutomationRunListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationRunListResponse>(value)?.runs)
        })
    }

    fn automation_run_steps(
        &self,
        request: AutomationRunStepListRequest,
    ) -> BackendFuture<'_, Vec<AutomationRunStep>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteAutomationRequest::ListSteps(
                vibex_core::RemoteAutomationStepListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationStepListResponse>(value)?.steps)
        })
    }

    fn start_automation_run(
        &self,
        request: MutationRequest<AutomationRunStartRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteAutomationRequest::StartRun(
                vibex_core::RemoteAutomationRunStartRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationRunResponse>(value)?.run)
        })
    }

    fn resume_automation_run(
        &self,
        request: MutationRequest<AutomationRunResumeRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteAutomationRequest::ResumeRun(
                vibex_core::RemoteAutomationRunResumeRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationRunResponse>(value)?.run)
        })
    }

    fn cancel_automation_run(
        &self,
        request: MutationRequest<AutomationRunCancelRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = vibex_core::RemoteAutomationRequest::CancelRun(
                vibex_core::RemoteAutomationRunCancelRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::Automation,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAutomationRunResponse>(value)?.run)
        })
    }

    fn refresh_detected_agent_versions(&self) -> BackendFuture<'_, usize> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::RefreshDetectedAgentVersions(
                vibex_core::RemoteProviderRefreshDetectedAgentVersionsRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(
                decode::<vibex_core::RemoteProviderRefreshDetectedAgentVersionsResponse>(value)?
                    .count,
            )
        })
    }

    fn agent_catalog(&self) -> BackendFuture<'_, AgentCatalogListResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListAgentCatalog(
                vibex_core::RemoteProviderListAgentCatalogRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderListAgentCatalogResponse>(value)?.catalog)
        })
    }

    fn acp_catalog_presets(&self) -> BackendFuture<'_, AcpProviderCatalogListResponse> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListAcpCatalogPresets(
                vibex_core::RemoteProviderListAcpCatalogPresetsRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderListAcpCatalogPresetsResponse>(value)?.catalog)
        })
    }

    fn acp_profile_config(
        &self,
        provider_profile_id: ProviderProfileId,
    ) -> BackendFuture<'_, AcpProviderConfig> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetAcpProfileConfig(
                vibex_core::RemoteProviderGetAcpProfileConfigRequest {
                    auth: this.auth(),
                    provider_profile_id,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderGetAcpProfileConfigResponse>(value)?.config)
        })
    }

    fn update_acp_profile_config(
        &self,
        request: MutationRequest<AcpProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::UpdateAcpProfileConfig(
                vibex_core::RemoteProviderUpdateAcpProfileConfigRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderUpdateAcpProfileConfigResponse>(value)?.profile)
        })
    }

    fn preview_native_import(
        &self,
        request: ProviderNativeImportPreviewRequest,
    ) -> BackendFuture<'_, ProviderNativeImportPreview> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::PreviewNativeImport(
                vibex_core::RemoteProviderPreviewNativeImportRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPreviewNativeImportResponse>(value)?.preview)
        })
    }

    fn create_profile_from_import(
        &self,
        request: MutationRequest<ProviderNativeImportCreateRequest>,
    ) -> BackendFuture<'_, ProviderNativeImportCreateResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateProfileFromImport(
                vibex_core::RemoteProviderCreateProfileFromImportRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderCreateProfileFromImportResponse>(value)?.result)
        })
    }

    fn preview_native_export(
        &self,
        request: ProviderNativeExportPreviewRequest,
    ) -> BackendFuture<'_, ProviderNativeExportPreview> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::PreviewNativeExport(
                vibex_core::RemoteProviderPreviewNativeExportRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderPreviewNativeExportResponse>(value)?.preview)
        })
    }

    fn apply_native_export(
        &self,
        request: MutationRequest<ProviderNativeExportApplyRequest>,
    ) -> BackendFuture<'_, ProviderNativeExportApplyResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::ApplyNativeExport(
                vibex_core::RemoteProviderApplyNativeExportRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderApplyNativeExportResponse>(value)?.result)
        })
    }

    fn rollback_native_export(
        &self,
        request: MutationRequest<ProviderNativeExportRollbackRequest>,
    ) -> BackendFuture<'_, ProviderNativeExportRollbackResult> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::RollbackNativeExport(
                vibex_core::RemoteProviderRollbackNativeExportRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderRollbackNativeExportResponse>(value)?.result)
        })
    }

    fn native_exports(
        &self,
        request: ProviderNativeExportListRequest,
    ) -> BackendFuture<'_, Vec<ProviderNativeExportRecordSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListNativeExports(
                vibex_core::RemoteProviderListNativeExportsRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderListNativeExportsResponse>(value)?.exports)
        })
    }

    fn usage_summaries(
        &self,
        request: ProviderUsageListRequest,
    ) -> BackendFuture<'_, Vec<ProviderUsageSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListUsageSummaries(
                vibex_core::RemoteProviderUsageSummaryListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderUsageSummaryListResponse>(value)?.summaries)
        })
    }

    fn management_snapshot(
        &self,
        request: ManagementSnapshotPayload,
    ) -> BackendFuture<'_, RemoteProviderManagementSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ManagementSnapshot(
                vibex_core::RemoteProviderManagementSnapshotRequest {
                    auth: this.auth(),
                    payload: request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteProviderManagementSnapshotResponse>(value)?.snapshot)
        })
    }

    fn export_diagnostics(
        &self,
        request: MutationRequest<DiagnosticExportPayload>,
    ) -> BackendFuture<'_, DiagnosticExportOutcome> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::ExportDiagnostics(
                vibex_core::RemoteDeviceDiagnosticsExportRequest {
                    auth: this.auth(),
                    payload: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceDiagnosticsExportResponse>(value)?.outcome)
        })
    }

    fn backup_create(
        &self,
        request: MutationRequest<BackupCreatePayload>,
    ) -> BackendFuture<'_, BackupCreateOutcome> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::BackupCreate(vibex_core::RemoteDeviceBackupCreateRequest {
                    auth: this.auth(),
                    payload: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceBackupCreateResponse>(value)?.outcome)
        })
    }

    fn backup_inspect(
        &self,
        request: BackupInspectPayload,
    ) -> BackendFuture<'_, BackupInspectOutcome> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteDeviceRequest::BackupInspect(vibex_core::RemoteDeviceBackupInspectRequest {
                    auth: this.auth(),
                    payload: request,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceBackupInspectResponse>(value)?.outcome)
        })
    }

    fn backup_restore(
        &self,
        request: MutationRequest<BackupRestorePayload>,
    ) -> BackendFuture<'_, BackupRestoreOutcome> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::BackupRestore(vibex_core::RemoteDeviceBackupRestoreRequest {
                    auth: this.auth(),
                    payload: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceBackupRestoreResponse>(value)?.outcome)
        })
    }

    fn relay_status(&self) -> BackendFuture<'_, RelayStatusSummary> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::RelayStatus(vibex_core::RemoteRelayStatusRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteRelayStatusResponse>(value)?.status)
        })
    }

    fn list_im_channels(&self) -> BackendFuture<'_, Vec<vibex_core::ImChannelSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListImChannels(vibex_core::RemoteImChannelListRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelListResponse>(value)?.channels)
        })
    }

    fn create_im_channel(
        &self,
        request: MutationRequest<vibex_core::ImChannelDraft>,
    ) -> BackendFuture<'_, vibex_core::ImChannelSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::CreateImChannel(vibex_core::RemoteImChannelCreateRequest {
                    auth: this.auth(),
                    draft: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelResponse>(value)?.channel)
        })
    }

    fn set_im_channel_enabled(
        &self,
        request: MutationRequest<vibex_core::ImChannelEnabledRequest>,
    ) -> BackendFuture<'_, vibex_core::ImChannelSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetImChannelEnabled(
                vibex_core::RemoteImChannelEnabledRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelResponse>(value)?.channel)
        })
    }

    fn set_im_channel_bot_token(
        &self,
        request: MutationRequest<vibex_core::ImChannelSecretUpdateRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetImChannelBotToken(
                vibex_core::RemoteImChannelBotTokenRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteImChannelAckResponse>(value)?;
            Ok(())
        })
    }

    fn set_im_channel_app_secret(
        &self,
        request: MutationRequest<vibex_core::ImChannelAppSecretUpdateRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetImChannelAppSecret(
                vibex_core::RemoteImChannelAppSecretRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteImChannelAckResponse>(value)?;
            Ok(())
        })
    }

    fn delete_im_channel(
        &self,
        request: MutationRequest<vibex_core::ImChannelId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::DeleteImChannel(vibex_core::RemoteImChannelIdRequest {
                    auth: this.auth(),
                    channel_id: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteImChannelAckResponse>(value)?;
            Ok(())
        })
    }

    fn set_im_channel_default_session(
        &self,
        request: MutationRequest<vibex_core::ImChannelDefaultSessionUpdate>,
    ) -> BackendFuture<'_, vibex_core::ImChannelSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetImChannelDefaultSession(
                vibex_core::RemoteImChannelDefaultSessionRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelResponse>(value)?.channel)
        })
    }

    fn set_im_channel_event_filter(
        &self,
        request: MutationRequest<vibex_core::ImChannelEventFilterUpdate>,
    ) -> BackendFuture<'_, vibex_core::ImChannelSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetImChannelEventFilter(
                vibex_core::RemoteImChannelEventFilterRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelResponse>(value)?.channel)
        })
    }

    fn set_im_channel_locale(
        &self,
        request: MutationRequest<vibex_core::ImChannelLocaleUpdate>,
    ) -> BackendFuture<'_, vibex_core::ImChannelSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetImChannelLocale(
                vibex_core::RemoteImChannelLocaleRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelResponse>(value)?.channel)
        })
    }

    fn test_im_channel(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> BackendFuture<'_, vibex_core::ImChannelTestReport> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::TestImChannel(vibex_core::RemoteImChannelIdRequest {
                    auth: this.auth(),
                    channel_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImChannelTestResponse>(value)?.report)
        })
    }

    fn create_im_pairing_code(
        &self,
        request: MutationRequest<vibex_core::ImPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::ImPairingCodeInfo> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateImPairingCode(
                vibex_core::RemoteImPairingCodeCreateRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImPairingCodeResponse>(value)?.pairing)
        })
    }

    fn list_im_principals(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> BackendFuture<'_, Vec<vibex_core::ImPrincipalSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListImPrincipals(vibex_core::RemoteImChannelIdRequest {
                    auth: this.auth(),
                    channel_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImPrincipalListResponse>(value)?.principals)
        })
    }

    fn revoke_im_principal(
        &self,
        request: MutationRequest<vibex_core::ImPrincipalId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::RevokeImPrincipal(
                vibex_core::RemoteImPrincipalRevokeRequest {
                    auth: this.auth(),
                    principal_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteImChannelAckResponse>(value)?;
            Ok(())
        })
    }

    fn list_im_bindings(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> BackendFuture<'_, Vec<vibex_core::ImBindingSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListImBindings(vibex_core::RemoteImChannelIdRequest {
                    auth: this.auth(),
                    channel_id,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteImBindingListResponse>(value)?.bindings)
        })
    }

    fn revoke_im_binding(
        &self,
        request: MutationRequest<vibex_core::ImBindingId>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::RevokeImBinding(vibex_core::RemoteImBindingRevokeRequest {
                    auth: this.auth(),
                    binding_id: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteImChannelAckResponse>(value)?;
            Ok(())
        })
    }

    fn list_compute_workers(
        &self,
        refresh_statuses: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::ComputeWorkerSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::ListComputeWorkers(
                vibex_core::RemoteComputeWorkersListRequest {
                    auth: this.auth(),
                    refresh_statuses,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteComputeWorkersListResponse>(value)?.workers)
        })
    }

    fn list_compute_jobs(
        &self,
        limit: usize,
    ) -> BackendFuture<'_, Vec<vibex_core::ComputeJobSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::ListComputeJobs(vibex_core::RemoteComputeJobsListRequest {
                    auth: this.auth(),
                    limit,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteComputeJobsListResponse>(value)?.jobs)
        })
    }

    fn set_compute_worker_enabled(
        &self,
        request: MutationRequest<vibex_backend::ComputeWorkerEnabledRequest>,
    ) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetComputeWorkerEnabled(
                vibex_core::RemoteComputeWorkerSetEnabledRequest {
                    auth: this.auth(),
                    device_id: request.payload.device_id,
                    enabled: request.payload.enabled,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let _ = decode::<vibex_core::RemoteImChannelAckResponse>(value)?;
            Ok(())
        })
    }

    fn cancel_compute_job(
        &self,
        request: MutationRequest<vibex_backend::ComputeJobCancelRequest>,
    ) -> BackendFuture<'_, vibex_core::ComputeJobSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CancelComputeJob(
                vibex_core::RemoteComputeJobCancelRequest {
                    auth: this.auth(),
                    job_id: request.payload.job_id,
                    reason: request.payload.reason,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteComputeJobCancelResponse>(value)?.job)
        })
    }

    fn create_compute_worker_pairing_code(
        &self,
        request: MutationRequest<Option<u32>>,
    ) -> BackendFuture<'_, vibex_core::ComputeWorkerPairingCodeResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CreateComputeWorkerPairingCode(
                vibex_core::RemoteComputeWorkerPairingCodeRequest {
                    auth: this.auth(),
                    ttl_ms: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteComputeWorkerPairingCodeResponse>(value)?.result)
        })
    }

    fn storage_usage(&self) -> BackendFuture<'_, vibex_core::StorageUsage> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::GetStorageUsage(vibex_core::RemoteStorageUsageRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteStorageUsageResponse>(value)?.usage)
        })
    }

    fn clear_storage(
        &self,
        request: MutationRequest<vibex_core::StorageCleanupKind>,
    ) -> BackendFuture<'_, vibex_core::StorageCleanupReport> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::ClearStorage(vibex_core::RemoteStorageClearRequest {
                    auth: this.auth(),
                    kind: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteStorageClearResponse>(value)?.report)
        })
    }

    fn get_network_proxy(&self) -> BackendFuture<'_, vibex_core::RuntimeNetworkProxyConfig> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteProviderRequest::GetNetworkProxy(vibex_core::RemoteNetworkProxyGetRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteNetworkProxyResponse>(value)?.config)
        })
    }

    fn set_network_proxy(
        &self,
        request: MutationRequest<vibex_core::RuntimeNetworkProxyConfig>,
    ) -> BackendFuture<'_, vibex_core::RuntimeNetworkProxyConfig> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::SetNetworkProxy(vibex_core::RemoteNetworkProxySetRequest {
                    auth: this.auth(),
                    config: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteNetworkProxyResponse>(value)?.config)
        })
    }

    fn test_network_proxy(
        &self,
        config: vibex_core::RuntimeNetworkProxyConfig,
    ) -> BackendFuture<'_, vibex_core::RuntimeNetworkProxyTestResult> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::TestNetworkProxy(
                vibex_core::RemoteNetworkProxyTestRequest {
                    auth: this.auth(),
                    config,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteNetworkProxyTestResponse>(value)?.result)
        })
    }

    fn agent_update_snapshot(&self) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetAgentUpdateSnapshot(
                vibex_core::RemoteAgentUpdateSnapshotRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn agent_update_settings(&self) -> BackendFuture<'_, vibex_core::AgentUpdateSettings> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::GetAgentUpdateSettings(
                vibex_core::RemoteAgentUpdateSettingsGetRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSettingsResponse>(value)?.settings)
        })
    }

    fn set_agent_update_settings(
        &self,
        request: MutationRequest<vibex_core::AgentUpdateSettings>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSettings> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::SetAgentUpdateSettings(
                vibex_core::RemoteAgentUpdateSettingsSetRequest {
                    auth: this.auth(),
                    settings: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSettingsResponse>(value)?.settings)
        })
    }

    fn check_all_agent_updates(
        &self,
        reason: vibex_core::AgentUpdateCheckReason,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteProviderRequest::CheckAllAgentUpdates(
                vibex_core::RemoteAgentUpdateCheckAllRequest {
                    auth: this.auth(),
                    reason,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn update_all_agents(
        &self,
        request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::UpdateAllAgents(vibex_core::RemoteAgentUpdateAllRequest {
                    auth: this.auth(),
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn update_agent(
        &self,
        request: MutationRequest<vibex_core::AgentId>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::UpdateAgent(vibex_core::RemoteAgentUpdateOneRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn rollback_agent(
        &self,
        request: MutationRequest<vibex_core::AgentId>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteProviderRequest::RollbackAgent(vibex_core::RemoteAgentRollbackOneRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn skip_agent_version(
        &self,
        request: MutationRequest<(vibex_core::AgentId, String)>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let (agent_id, version) = request.payload;
            let payload = RemoteProviderRequest::SkipAgentVersion(
                vibex_core::RemoteAgentSkipVersionRequest {
                    auth: this.auth(),
                    agent_id,
                    version,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn cancel_pending_agent_update(
        &self,
        request: MutationRequest<vibex_core::AgentId>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::CancelPendingAgentUpdate(
                vibex_core::RemoteAgentCancelPendingUpdateRequest {
                    auth: this.auth(),
                    agent_id: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }

    fn dismiss_completed_agent_updates(
        &self,
        request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteProviderRequest::DismissCompletedAgentUpdates(
                vibex_core::RemoteAgentDismissCompletedUpdatesRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::ProviderSettings,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteAgentUpdateSnapshotResponse>(value)?.snapshot)
        })
    }
}

impl DeviceBackend for WebRemoteBackend {
    fn create_pairing_offer(
        &self,
        _request: MutationRequest<RemoteCreatePairingCodeRequest>,
    ) -> BackendFuture<'_, RemoteCreatePairingCodeResponse> {
        self.unsupported(
            "remote_device_pairing_unavailable",
            "a remote client cannot create a new pairing offer",
        )
    }

    fn create_pairing_offer_v2(
        &self,
        request: MutationRequest<RemoteCreatePairingOfferRequest>,
    ) -> BackendFuture<'_, RemoteCreatePairingOfferResponse> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::CreatePairingOffer(RemoteDeviceCreatePairingOfferRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode(value)
        })
    }

    fn cancel_pairing_offer(
        &self,
        request: MutationRequest<vibex_core::RemoteCancelPairingOfferRequest>,
    ) -> BackendFuture<'_, RemotePairingOfferSummary> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::CancelPairingOffer(RemoteDeviceCancelPairingOfferRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }

    fn start_lan_pairing(
        &self,
        request: MutationRequest<vibex_core::RemoteStartLanPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::StartLanPairing(
                vibex_core::RemoteDeviceStartLanPairingRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            // Opening a window probes the Direct route and raises the mDNS
            // advertisement, which is slower than a trust-store write.
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::RemoteDeviceLanPairingResponse>(value)?
                .window
                .ok_or_else(lan_pairing_window_missing)
        })
    }

    fn start_zero_config_lan_pairing(
        &self,
        request: MutationRequest<vibex_core::RemoteStartLanPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::StartZeroConfigLanPairing(
                vibex_core::RemoteDeviceStartZeroConfigLanPairingRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            // Widening a listener and raising a handshake is slower than a
            // trust-store write, like the legacy window.
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<vibex_core::RemoteDeviceLanPairingResponse>(value)?
                .window
                .ok_or_else(lan_pairing_window_missing)
        })
    }

    fn lan_pairing_window(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::RemoteLanPairingWindowSnapshot>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteDeviceRequest::LanPairingStatus(
                vibex_core::RemoteDeviceLanPairingStatusRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceLanPairingResponse>(value)?.window)
        })
    }

    fn decide_lan_pairing(
        &self,
        request: MutationRequest<vibex_core::RemoteLanPairingDecision>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::DecideLanPairing(
                vibex_core::RemoteDeviceLanPairingDecisionRequest {
                    auth: this.auth(),
                    decision: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode::<vibex_core::RemoteDeviceLanPairingResponse>(value)?
                .window
                .ok_or_else(lan_pairing_window_missing)
        })
    }

    fn cancel_lan_pairing(&self) -> BackendFuture<'_, ()> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteDeviceRequest::CancelLanPairing(
                vibex_core::RemoteDeviceCancelLanPairingRequest { auth: this.auth() },
            );
            this.rpc(
                RemoteOperationKind::DeviceManagement,
                payload,
                None,
                None,
                vibex_core::RemoteTimeoutClass::Standard,
            )
            .await?;
            Ok(())
        })
    }

    fn list_devices(&self) -> BackendFuture<'_, Vec<RemoteDeviceDetail>> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteDeviceRequest::ListDevices(RemoteDeviceListRequest { auth: this.auth() });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<RemoteDeviceListResponse>(value)?.devices)
        })
    }

    fn pairing_publications(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::RemotePairingPublicationSummary>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteDeviceRequest::PairingPublications(
                vibex_core::RemoteDevicePairingPublicationsRequest { auth: this.auth() },
            );
            // A status read: no idempotency key, nothing to retry-merge, and the
            // answer is a fresh read each time because a route can come up or go
            // down between two of them.
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDevicePairingPublicationsResponse>(value)?.publications)
        })
    }

    fn pairing_offer_status(
        &self,
        request: vibex_core::RemotePairingOfferStatusRequest,
    ) -> BackendFuture<'_, vibex_core::RemotePairingOfferSummary> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteDeviceRequest::PairingOfferStatus(
                vibex_core::RemoteDevicePairingOfferStatusRequest {
                    auth: this.auth(),
                    request,
                },
            );
            // A status read, like the publication list: a fresh answer each time,
            // because the offer can be claimed between two of them.
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }

    fn revoke_device(
        &self,
        request: MutationRequest<RemoteRevokeDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::RevokeDevice(RemoteDeviceRevokeRequest {
                auth: this.auth(),
                request: request.payload,
            });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }

    /// The name the runtime published when this client attached.
    ///
    /// Read from the handshake rather than asked for: `/info` already carries
    /// it, so a client that reconnects reads a name that changed while it was
    /// away, and one that renamed it reads the answer to its own write. An empty
    /// answer is a runtime that predates the field.
    fn runtime_name(&self) -> BackendFuture<'_, String> {
        let this = self.clone();
        Box::pin(async move {
            Ok(this
                .transport
                .server_info()
                .map(|info| info.server_display_name)
                .unwrap_or_default())
        })
    }

    fn restore_device(
        &self,
        request: MutationRequest<vibex_core::RemoteRestoreDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::RestoreDevice(vibex_core::RemoteDeviceRestoreRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }

    fn delete_device(
        &self,
        request: MutationRequest<vibex_core::RemoteDeleteDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::DeleteDevice(vibex_core::RemoteDeviceDeleteRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }

    fn rename_device(
        &self,
        request: MutationRequest<RemoteRenameDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::RenameDevice(vibex_core::RemoteDeviceRenameRequest {
                    auth: this.auth(),
                    request: request.payload,
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            decode(value)
        })
    }

    fn rename_runtime(&self, request: MutationRequest<String>) -> BackendFuture<'_, String> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload =
                RemoteDeviceRequest::RenameRuntime(vibex_core::RemoteDeviceRenameRuntimeRequest {
                    auth: this.auth(),
                    request: vibex_core::RemoteRenameRuntimeRequest {
                        display_name: request.payload,
                    },
                });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteRuntimeRenameResponse>(value)?.display_name)
        })
    }

    fn audit_records(
        &self,
        request: RemoteAuditListRequest,
    ) -> BackendFuture<'_, Vec<RemoteAuditRecord>> {
        let this = self.clone();
        Box::pin(async move {
            let payload = vibex_core::RemoteDeviceRequest::ListAudit(
                vibex_core::RemoteDeviceAuditListRequest {
                    auth: this.auth(),
                    request,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceAuditListResponse>(value)?.records)
        })
    }

    fn list_devices_with_presence(
        &self,
    ) -> BackendFuture<'_, (Vec<RemoteDeviceDetail>, Vec<vibex_core::DeviceId>)> {
        let this = self.clone();
        Box::pin(async move {
            let payload =
                RemoteDeviceRequest::ListDevices(RemoteDeviceListRequest { auth: this.auth() });
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            let decoded: RemoteDeviceListResponse = decode(value)?;
            Ok((decoded.devices, decoded.connected_device_ids))
        })
    }

    fn remote_connectivity_snapshot(
        &self,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteDeviceRequest::GetRemoteConnectivitySnapshot(
                vibex_core::RemoteDeviceConnectivitySnapshotRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }

    fn enable_remote_connectivity_method(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityEnableRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::EnableRemoteConnectivityMethod(
                vibex_core::RemoteDeviceEnableConnectivityMethodRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }

    fn disable_remote_connectivity_method(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityMethod>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::DisableRemoteConnectivityMethod(
                vibex_core::RemoteDeviceDisableConnectivityMethodRequest {
                    auth: this.auth(),
                    method: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }

    fn repair_remote_connectivity_method(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityMethod>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::RepairRemoteConnectivityMethod(
                vibex_core::RemoteDeviceRepairConnectivityMethodRequest {
                    auth: this.auth(),
                    method: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }

    fn disable_all_remote_connectivity(
        &self,
        request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::DisableAllRemoteConnectivity(
                vibex_core::RemoteDeviceDisableAllConnectivityRequest { auth: this.auth() },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }

    fn set_local_clients_enabled(
        &self,
        request: MutationRequest<bool>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::SetLocalClientsEnabled(
                vibex_core::RemoteDeviceSetLocalClientsEnabledRequest {
                    auth: this.auth(),
                    enabled: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }

    fn probe_relay_info(
        &self,
        origin: String,
    ) -> BackendFuture<'_, vibex_core::RelayPublicationInfo> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteDeviceRequest::ProbeRelayInfo(
                vibex_core::RemoteDeviceProbeRelayInfoRequest {
                    auth: this.auth(),
                    origin,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceProbeRelayInfoResponse>(value)?.info)
        })
    }

    fn record_claimed_pairing_entry(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityClaimedEntryRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let this = self.clone();
        Box::pin(async move {
            request.validate()?;
            let key = Self::mutation_key(&request);
            let payload = RemoteDeviceRequest::RecordClaimedPairingEntry(
                vibex_core::RemoteDeviceRecordClaimedPairingEntryRequest {
                    auth: this.auth(),
                    request: request.payload,
                },
            );
            let value = this
                .rpc(
                    RemoteOperationKind::DeviceManagement,
                    payload,
                    Some(request.request_id),
                    Some((&key, request.expected_revision.as_deref(), None)),
                    vibex_core::RemoteTimeoutClass::Standard,
                )
                .await?;
            Ok(decode::<vibex_core::RemoteDeviceConnectivitySnapshotResponse>(value)?.snapshot)
        })
    }
}

fn decode<T: DeserializeOwned>(value: serde_json::Value) -> BackendResult<T> {
    serde_json::from_value(value).map_err(|error| {
        BackendError::failed(
            "remote_payload_decode_failed",
            format!("remote typed response could not be decoded: {error}"),
        )
    })
}

/// A window was expected and the runtime answered without one.
///
/// Opening or deciding a request answers with the window it changed, so an
/// absent window means the runtime dropped it between the call and the reply —
/// the advertisement is gone and the client should re-read rather than pretend
/// it still holds one.
fn lan_pairing_window_missing() -> BackendError {
    BackendError::failed(
        "remote_lan_pairing_window_missing",
        "the runtime answered without the LAN pairing window it was asked about",
    )
}

fn is_unknown_mutation_error(error: &BackendError) -> bool {
    matches!(
        error.code.as_str(),
        "remote_rpc_timeout"
            | "remote_rpc_result_unknown"
            | "remote_socket_write_failed"
            | "remote_socket_write_timeout"
    )
}

fn summary_to_backend(summary: ProjectWorkspaceSummary) -> WorkspaceSummary {
    WorkspaceSummary {
        project: summary.project,
        workspace: summary.workspace,
        git_branch: summary.git_branch,
    }
}

/// Capability snapshot derived from the server's advertised features and the
/// device grant.
///
/// The granted snapshot is diffed against the authority's support set so
/// operations the server accepts but this device may not perform are reported
/// as `RequiresPermission` instead of silently disappearing from the set.
fn remote_capabilities(info: Option<&vibex_core::RemoteServerInfoV2>) -> BackendCapabilitySnapshot {
    let supported = remote_capabilities_for_grant(info, true);
    let mut granted = remote_capabilities_for_grant(info, false);
    granted.agent = mark_permission_required(supported.agent, granted.agent);
    granted.workspace = mark_permission_required(supported.workspace, granted.workspace);
    granted.file = mark_permission_required(supported.file, granted.file);
    granted.git = mark_permission_required(supported.git, granted.git);
    granted.terminal = mark_permission_required(supported.terminal, granted.terminal);
    granted.management = mark_permission_required(supported.management, granted.management);
    granted.device = mark_permission_required(supported.device, granted.device);
    granted
}

fn mark_permission_required(
    supported: DomainCapabilities,
    mut granted: DomainCapabilities,
) -> DomainCapabilities {
    let denied = supported
        .operations
        .difference(&granted.operations)
        .copied()
        .collect::<BTreeSet<_>>();
    if denied.is_empty() {
        return granted;
    }
    if granted.operations.is_empty() {
        granted.availability = vibex_backend::CapabilityAvailability::RequiresPermission;
    }
    granted.permission_required = denied;
    granted
}

fn remote_capabilities_for_grant(
    info: Option<&vibex_core::RemoteServerInfoV2>,
    assume_permitted: bool,
) -> BackendCapabilitySnapshot {
    use BackendOperation::*;
    let features = info
        .map(|info| {
            info.enabled_features
                .iter()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
        })
        .unwrap_or_default();
    let has_agent = features.is_empty() || features.contains("agent");
    let has_team = features.contains("agent_team");
    let has_agent_account_auth = features.contains("agent_account_auth");
    let has_timeline_display_settings = features.contains("agent_timeline_display_settings");
    let has_composer_draft = features.contains("agent_composer_draft");
    let has_agent_tools = features.contains("agent_tools");
    let has_local_history = features.contains("local_history");
    let has_workbench = features.is_empty() || features.contains("workspace_file");
    let has_file_write_bytes = features.contains("file_write_bytes");
    let has_git = features.is_empty() || features.contains("git");
    let has_git_patch_branch = features.contains("git_patch_branch");
    let has_stash = features.contains("git_stash");
    let has_worktree_read = features.contains("git_worktree_read");
    let has_worktree_lifecycle = features.contains("git_worktree_lifecycle");
    let has_terminal = features.is_empty() || features.contains("terminal");
    let has_provider = features.is_empty() || features.contains("provider_settings");
    let has_provider_management = has_provider && features.contains("provider_management");
    let has_management_snapshot = features.contains("management_snapshot");
    let has_helper_ai = features.contains("helper_ai");
    let has_im_channels = features.contains("im_channels");
    let has_compute_workers = features.contains("compute_workers");
    let has_model_routes = features.contains("model_routes");
    let has_storage = features.contains("storage");
    let has_network_proxy = features.contains("network_proxy");
    let has_agent_updates = features.contains("agent_updates");
    let has_scheduled_tasks = features.contains("scheduled_tasks");
    let has_automation = features.contains("automation");
    let has_device = features.contains("device_management");
    let has_recovery = features.contains("recovery");
    let has_device_pairing = features.contains("device_pairing");
    let has_lan_pairing = features.contains("device_lan_pairing");
    let has_zero_config_lan_pairing = features.contains("device_zero_config_lan_pairing");
    // Not tied to `device_pairing`: a runtime with no published route is the one
    // whose publication list has to be readable, or the client cannot say why
    // there is nothing to pair with.
    let has_pairing_publications = features.contains("device_pairing_publications");
    let has_device_connectivity = features.contains("device_connectivity");
    // The trust store's newer verbs: a peer that predates them answers the RPC
    // with a protocol error, so the client asks before it offers the key.
    let has_restore_device = features.contains("device_restore");
    let has_delete_device = features.contains("device_delete");
    let has_browser = features.contains("browser");
    let has_browser_frames = has_browser && features.contains("browser_frames");
    let has_phone_control = features.contains("phone_control");
    let has_phone_frames = has_phone_control && features.contains("phone_frames");
    let has_computer_use = features.contains("computer_use");
    let has_computer_frames = has_computer_use && features.contains("computer_frames");
    let has_office = features.contains("office");
    let permits = |action: RemoteActionClass| {
        if assume_permitted {
            return true;
        }
        info.and_then(|info| {
            if info.device_permissions.is_empty() {
                None
            } else {
                Some(info.device_permissions.contains(&action))
            }
        })
        .unwrap_or(true)
    };
    BackendCapabilitySnapshot {
        schema_version: BACKEND_CAPABILITY_SCHEMA_VERSION.to_string(),
        revision: 1,
        browser: if has_browser {
            available_filtered([
                (BrowserAvailability, permits(RemoteActionClass::ReadProject)),
                (BrowserSessionList, permits(RemoteActionClass::ReadProject)),
                (
                    BrowserSessionOpen,
                    permits(RemoteActionClass::MutateTerminal),
                ),
                (
                    BrowserSessionSnapshot,
                    permits(RemoteActionClass::ReadProject),
                ),
                (BrowserTabCreate, permits(RemoteActionClass::MutateTerminal)),
                (BrowserTabClose, permits(RemoteActionClass::MutateTerminal)),
                (BrowserTabSelect, permits(RemoteActionClass::MutateTerminal)),
                (
                    BrowserFrameSubscribe,
                    has_browser_frames && permits(RemoteActionClass::ReadProject),
                ),
                (BrowserInput, permits(RemoteActionClass::MutateTerminal)),
                (BrowserViewport, permits(RemoteActionClass::MutateTerminal)),
                (
                    BrowserDialogResolve,
                    permits(RemoteActionClass::MutateTerminal),
                ),
            ])
        } else {
            unavailable()
        },
        phone: if has_phone_control {
            available_filtered([
                (PhoneRead, permits(RemoteActionClass::ReadDeviceManagement)),
                (
                    PhoneControl,
                    permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    PhoneStream,
                    has_phone_frames && permits(RemoteActionClass::ReadDeviceManagement),
                ),
            ])
        } else {
            unavailable()
        },
        computer: if has_computer_use {
            available_filtered([
                (ComputerRead, permits(RemoteActionClass::ReadProject)),
                (ComputerControl, permits(RemoteActionClass::MutateTerminal)),
                (
                    ComputerStream,
                    has_computer_frames && permits(RemoteActionClass::ReadProject),
                ),
            ])
        } else {
            unavailable()
        },
        office: if has_office {
            available_filtered([
                (OfficeRead, permits(RemoteActionClass::ReadProject)),
                (OfficeMutate, permits(RemoteActionClass::MutateFile)),
            ])
        } else {
            unavailable()
        },
        agent: if has_agent {
            available_filtered([
                (
                    AgentTeamRead,
                    has_team && permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentTeamMutate,
                    has_team && permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentSessionAccess,
                    has_team && permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentSendMessageWithMentions,
                    has_team && permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentGoalControl,
                    has_team && permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentTeamPresentation,
                    has_team && permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentListSessions,
                    permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentOpenSession,
                    permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentCreateSession,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentFetchTimeline,
                    permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentFetchTimelineItem,
                    permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentGetTimelineDisplaySettings,
                    has_timeline_display_settings && permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentGetComposerDraft,
                    has_composer_draft && permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentSendMessage,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentContinueTurn,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentInterrupt,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentManageSession,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentForkSession,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentResolveApproval,
                    permits(RemoteActionClass::ResolvePermission),
                ),
                (
                    AgentRespondElicitation,
                    permits(RemoteActionClass::ResolveElicitation),
                ),
                (
                    AgentSwitchRuntime,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentAuthRead,
                    has_agent_account_auth && permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentAuthManage,
                    has_agent_account_auth && permits(RemoteActionClass::MutateAgentAuthentication),
                ),
                (
                    AgentSidebarOrganizationRead,
                    permits(RemoteActionClass::ReadAgentSession),
                ),
                (
                    AgentSidebarOrganizationMutate,
                    permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentToolPreferences,
                    has_agent_tools && permits(RemoteActionClass::MutateAgentSession),
                ),
                (
                    AgentLocalHistory,
                    has_local_history && permits(RemoteActionClass::MutateAgentSession),
                ),
            ])
        } else {
            unavailable()
        },
        workspace: if has_workbench {
            available_filtered([
                (
                    BackendOperation::WorkspaceList,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::WorkspaceOpen,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::WorkspaceTemporarySessionRoot,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::WorkspaceBrowseDirectories,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::WorkspaceDelete,
                    permits(RemoteActionClass::MutateFile),
                ),
            ])
        } else {
            unavailable()
        },
        file: if has_workbench {
            available_filtered([
                (
                    BackendOperation::FileTree,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::FileSearch,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::FileRead,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::FileWrite,
                    permits(RemoteActionClass::MutateFile),
                ),
                (
                    BackendOperation::FileWriteBytes,
                    has_file_write_bytes && permits(RemoteActionClass::MutateFile),
                ),
                (
                    BackendOperation::FileCreateDirectory,
                    permits(RemoteActionClass::MutateFile),
                ),
                (
                    BackendOperation::FileCopy,
                    permits(RemoteActionClass::MutateFile),
                ),
                (
                    BackendOperation::FileMove,
                    info.is_some() && permits(RemoteActionClass::MutateFile),
                ),
                (
                    BackendOperation::FileDelete,
                    info.is_some() && permits(RemoteActionClass::MutateFile),
                ),
            ])
        } else {
            unavailable()
        },
        git: if has_git {
            available_filtered([
                (
                    BackendOperation::GitStatus,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitDiff,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitStage,
                    permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitUnstage,
                    permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitCommit,
                    permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitHistory,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitCommitDetail,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitBranchList,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitBranchMutate,
                    has_git_patch_branch && permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitApplyPatch,
                    has_git_patch_branch && permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitRevert,
                    permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitRemoteAction,
                    permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitStashRead,
                    has_stash && permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitStashMutate,
                    has_stash && permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitWorktreeRenameBranch,
                    permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitWorktreeRead,
                    has_worktree_read && permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::GitWorktreeCreate,
                    has_worktree_lifecycle && permits(RemoteActionClass::MutateGit),
                ),
                (
                    BackendOperation::GitWorktreeLifecycleMutate,
                    has_worktree_lifecycle && permits(RemoteActionClass::MutateGit),
                ),
            ])
        } else {
            unavailable()
        },
        terminal: if has_terminal {
            available_filtered([
                (
                    BackendOperation::TerminalList,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::TerminalCreate,
                    permits(RemoteActionClass::MutateTerminal),
                ),
                (
                    BackendOperation::TerminalAttach,
                    permits(RemoteActionClass::ReadProject),
                ),
                (
                    BackendOperation::TerminalInput,
                    permits(RemoteActionClass::MutateTerminal),
                ),
                (
                    BackendOperation::TerminalResize,
                    permits(RemoteActionClass::MutateTerminal),
                ),
                (
                    BackendOperation::TerminalClose,
                    permits(RemoteActionClass::MutateTerminal),
                ),
            ])
        } else {
            unavailable()
        },
        management: if has_provider {
            available_filtered([
                (
                    BackendOperation::ManagementAgents,
                    has_provider_management && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementProfiles,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementProfileSelect,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderProjectionRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderProjectionMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderSecretMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderDisplayOrderRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderDisplayOrderMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderProfileTest,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementProviderModelFetch,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementCapabilityRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementCapabilityProbe,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementMcpRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementMcpMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementSkillsRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementSkillsMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementPromptsRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementPromptsMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementHooksRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementHooksMutate,
                    has_provider_management && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementScheduledRead,
                    has_scheduled_tasks && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementScheduledMutate,
                    has_scheduled_tasks
                        && has_provider_management
                        && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementAutomationRead,
                    has_automation && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementAutomationMutate,
                    has_automation
                        && has_provider_management
                        && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementRuntimeProbeRead,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementRuntimeProbeMutate,
                    permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementHealth,
                    permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementRelay,
                    has_management_snapshot && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementHelperAi,
                    has_helper_ai && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementImChannels,
                    has_im_channels && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementComputeWorkers,
                    has_compute_workers && permits(RemoteActionClass::ReadDeviceManagement),
                ),
                (
                    BackendOperation::ManagementModelRoutes,
                    has_model_routes && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementStorage,
                    has_storage && permits(RemoteActionClass::ReadProviderSettings),
                ),
                (
                    BackendOperation::ManagementNetworkProxy,
                    has_network_proxy && permits(RemoteActionClass::MutateProviderSettings),
                ),
                (
                    BackendOperation::ManagementAgentUpdates,
                    has_agent_updates && permits(RemoteActionClass::ReadProviderSettings),
                ),
            ])
        } else {
            unavailable()
        },
        device: if has_device {
            available_filtered([
                (
                    BackendOperation::DevicePairing,
                    has_device_pairing && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceLanPairing,
                    has_lan_pairing && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceZeroConfigLanPairing,
                    has_zero_config_lan_pairing
                        && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceList,
                    permits(RemoteActionClass::ReadDeviceManagement),
                ),
                (
                    BackendOperation::DevicePairingPublications,
                    has_pairing_publications && permits(RemoteActionClass::ReadDeviceManagement),
                ),
                (
                    BackendOperation::DeviceConnectivity,
                    has_device_connectivity && permits(RemoteActionClass::ReadDeviceManagement),
                ),
                (
                    BackendOperation::DeviceRevoke,
                    permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceRename,
                    permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceRestore,
                    has_restore_device && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceDelete,
                    has_delete_device && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::DeviceAudit,
                    permits(RemoteActionClass::ReadDeviceManagement),
                ),
                (
                    BackendOperation::RecoveryDiagnosticsExport,
                    has_recovery && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::RecoveryBackupCreate,
                    has_recovery && permits(RemoteActionClass::MutateDeviceManagement),
                ),
                (
                    BackendOperation::RecoveryBackupInspect,
                    has_recovery && permits(RemoteActionClass::ReadDeviceManagement),
                ),
                (
                    BackendOperation::RecoveryBackupRestore,
                    has_recovery && permits(RemoteActionClass::MutateDeviceManagement),
                ),
            ])
        } else {
            unavailable()
        },
    }
}

fn available_filtered(
    operations: impl IntoIterator<Item = (BackendOperation, bool)>,
) -> DomainCapabilities {
    DomainCapabilities::available(
        operations
            .into_iter()
            .filter_map(|(operation, allowed)| allowed.then_some(operation)),
    )
}

fn unavailable() -> DomainCapabilities {
    DomainCapabilities {
        availability: vibex_backend::CapabilityAvailability::Unsupported,
        operations: BTreeSet::new(),
        permission_required: BTreeSet::new(),
    }
}

impl WebRemoteBackend {
    pub fn execute_bot_action_raw(
        &self,
        action: vibex_core::RemoteBotAction,
    ) -> BackendFuture<'_, serde_json::Value> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                auth: this.auth(),
                request: action,
            });
            let response = this
                .rpc_response(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            // Actions returning `()` (e.g. DeleteBotRoom) or `Option::None` serialize
            // to JSON `null`, which serde decodes back into `RemoteRpcResponseV2::payload = None`.
            Ok(response.payload.unwrap_or(serde_json::Value::Null))
        })
    }

    fn bot_rpc<T: DeserializeOwned + Send + 'static>(
        &self,
        action: vibex_core::RemoteBotAction,
    ) -> BackendFuture<'_, T> {
        let this = self.clone();
        Box::pin(async move {
            let value = this.execute_bot_action_raw(action).await?;
            decode::<T>(value)
        })
    }
}

struct RemoteBotEventSubscription {
    transport: Arc<dyn RemoteTransport>,
}

impl vibex_backend::BotEventSubscription for RemoteBotEventSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::BotEvent>> {
        let transport = Arc::clone(&self.transport);
        Box::pin(async move {
            loop {
                match transport.next_bot_event().await? {
                    None | Some(RemoteTransportEvent::Closed) => return Ok(None),
                    Some(RemoteTransportEvent::Control(
                        vibex_core::RemoteControlMessageV2::Close(_),
                    )) => {
                        return Ok(None);
                    }
                    Some(RemoteTransportEvent::Event(inbound))
                        if inbound.event.channel == "bot" =>
                    {
                        let Some(payload) = inbound.event.payload else {
                            continue;
                        };
                        match serde_json::from_value::<vibex_core::BotEvent>(payload) {
                            Ok(bot_event) => return Ok(Some(bot_event)),
                            Err(_) => continue,
                        }
                    }
                    Some(_) => continue,
                }
            }
        })
    }
}

struct RemoteBotLiveEventSubscription {
    transport: Arc<dyn RemoteTransport>,
}

impl vibex_backend::BotLiveEventSubscription for RemoteBotLiveEventSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::BotLiveCoPilotEvent>> {
        let transport = Arc::clone(&self.transport);
        Box::pin(async move {
            loop {
                match transport.next_bot_event().await? {
                    None | Some(RemoteTransportEvent::Closed) => return Ok(None),
                    Some(RemoteTransportEvent::Control(
                        vibex_core::RemoteControlMessageV2::Close(_),
                    )) => {
                        return Ok(None);
                    }
                    Some(RemoteTransportEvent::Event(inbound))
                        if inbound.event.channel == "bot" =>
                    {
                        let Some(payload) = inbound.event.payload else {
                            continue;
                        };
                        if let Ok(vibex_core::BotEvent::LiveCoPilotEvent { event }) =
                            serde_json::from_value::<vibex_core::BotEvent>(payload)
                        {
                            return Ok(Some(*event));
                        }
                    }
                    Some(_) => continue,
                }
            }
        })
    }
}

impl vibex_backend::BotBackend for WebRemoteBackend {
    fn subscribe_bot_events(&self) -> BackendResult<Box<dyn vibex_backend::BotEventSubscription>> {
        Ok(Box::new(RemoteBotEventSubscription {
            transport: Arc::clone(&self.transport),
        }))
    }

    fn subscribe_bot_live_events(
        &self,
    ) -> BackendResult<Box<dyn vibex_backend::BotLiveEventSubscription>> {
        Ok(Box::new(RemoteBotLiveEventSubscription {
            transport: Arc::clone(&self.transport),
        }))
    }

    fn steer_bot_message(
        &self,
        request: MutationRequest<vibex_core::SteerAgentMessageRequest>,
    ) -> BackendFuture<'_, vibex_core::SteerAgentMessageResult> {
        <Self as vibex_backend::AgentBackend>::steer_message(self, request)
    }

    fn list_bots(&self, include_archived: bool) -> BackendFuture<'_, Vec<vibex_core::BotRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBots { include_archived })
    }

    fn get_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::GetBot { bot_id })
    }

    fn create_bot(
        &self,
        request: vibex_core::CreateBotRequest,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::CreateBot(Box::new(request)))
    }

    fn update_bot(
        &self,
        bot_id: vibex_core::BotId,
        request: vibex_core::UpdateBotRequest,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpdateBot {
            bot_id,
            request: Box::new(request),
        })
    }

    fn delete_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::DeleteBot { bot_id })
    }

    fn pause_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::PauseBot { bot_id })
    }

    fn resume_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::ResumeBot { bot_id })
    }

    fn pause_all_bots(&self) -> BackendFuture<'_, usize> {
        self.bot_rpc(vibex_core::RemoteBotAction::PauseAllBots)
    }

    fn resume_all_bots(&self) -> BackendFuture<'_, usize> {
        self.bot_rpc(vibex_core::RemoteBotAction::ResumeAllBots)
    }

    fn start_fresh_home_chat(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, AgentSession> {
        self.bot_rpc(vibex_core::RemoteBotAction::StartFreshHomeChat { bot_id })
    }

    fn switch_home_session(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSession> {
        self.bot_rpc(vibex_core::RemoteBotAction::SwitchHomeSession { bot_id, session_id })
    }

    fn create_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        title: Option<String>,
    ) -> BackendFuture<'_, AgentSession> {
        self.bot_rpc(vibex_core::RemoteBotAction::CreateDirectTopic { bot_id, title })
    }

    fn prepare_standby_topic(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::PrepareStandbyTopic { bot_id })
    }

    fn rename_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
        title: String,
    ) -> BackendFuture<'_, AgentSession> {
        self.bot_rpc(vibex_core::RemoteBotAction::RenameDirectTopic {
            bot_id,
            session_id,
            title,
        })
    }

    fn archive_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
        archived: bool,
    ) -> BackendFuture<'_, AgentSession> {
        self.bot_rpc(vibex_core::RemoteBotAction::ArchiveDirectTopic {
            bot_id,
            session_id,
            archived,
        })
    }

    fn delete_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::DeleteDirectTopic { bot_id, session_id })
    }

    fn fork_btw_to_topic(
        &self,
        bot_id: vibex_core::BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
    ) -> BackendFuture<'_, AgentSession> {
        self.bot_rpc(vibex_core::RemoteBotAction::ForkBtwToTopic {
            bot_id,
            source_session_id,
            question,
            answer,
        })
    }

    fn request_direct_context_reset(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotDirectContextResetState> {
        self.bot_rpc(vibex_core::RemoteBotAction::RequestDirectContextReset { bot_id, session_id })
    }

    fn cancel_direct_context_reset(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotDirectContextResetState> {
        self.bot_rpc(vibex_core::RemoteBotAction::CancelDirectContextReset { bot_id, session_id })
    }

    fn list_home_sessions(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotHomeSessionSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListHomeSessions { bot_id })
    }

    fn list_bot_sessions(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotSessionLink>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotSessions { bot_id })
    }

    fn send_bot_message(
        &self,
        request: vibex_core::SendBotMessageRequest,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        self.bot_rpc(vibex_core::RemoteBotAction::SendBotMessage(Box::new(
            request,
        )))
    }

    fn get_bot_status(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, vibex_core::BotStatusSnapshot> {
        let this = self.clone();
        Box::pin(async move {
            let mut status = this
                .bot_rpc::<vibex_core::BotStatusSnapshot>(
                    vibex_core::RemoteBotAction::GetBotStatus { bot_id },
                )
                .await?;
            this.filter_fallback_dismissed_offers(&mut status);
            Ok(status)
        })
    }

    fn list_bot_statuses(&self) -> BackendFuture<'_, Vec<vibex_core::BotStatusSnapshot>> {
        let this = self.clone();
        Box::pin(async move {
            match this
                .bot_rpc::<Vec<vibex_core::BotStatusSnapshot>>(
                    vibex_core::RemoteBotAction::ListBotStatuses,
                )
                .await
            {
                Ok(mut statuses) => {
                    for status in &mut statuses {
                        this.filter_fallback_dismissed_offers(status);
                    }
                    Ok(statuses)
                }
                Err(list_err) => {
                    if matches!(
                        list_err.kind,
                        vibex_backend::BackendErrorKind::Offline
                            | vibex_backend::BackendErrorKind::Permission
                            | vibex_backend::BackendErrorKind::Unsupported
                            | vibex_backend::BackendErrorKind::Loading
                    ) {
                        return Err(list_err);
                    }
                    // Compatibility fallback for older runtimes whose bulk
                    // `ListBotStatuses` aborts when a single Bot's rows contain
                    // a newer schema variant (for example `bot_sessions.kind`):
                    // list active Bots and hydrate statuses individually,
                    // synthesizing a degraded snapshot only for Bots whose
                    // per-Bot status still fails.
                    let bots = match this
                        .bot_rpc::<Vec<vibex_core::BotRecord>>(
                            vibex_core::RemoteBotAction::ListBots {
                                include_archived: false,
                            },
                        )
                        .await
                    {
                        Ok(bots) => bots,
                        Err(_) => return Err(list_err),
                    };
                    let active_bots: Vec<vibex_core::BotRecord> = bots
                        .into_iter()
                        .filter(|bot| bot.archived_at_ms.is_none())
                        .collect();
                    if active_bots.is_empty() {
                        return Ok(Vec::new());
                    }
                    let status_futs = active_bots.into_iter().map(|bot| {
                        let client = this.clone();
                        let bot_id = bot.id.clone();
                        async move {
                            let res = client
                                .bot_rpc::<vibex_core::BotStatusSnapshot>(
                                    vibex_core::RemoteBotAction::GetBotStatus { bot_id },
                                )
                                .await;
                            (bot, res)
                        }
                    });
                    let results = futures_util::future::join_all(status_futs).await;
                    let any_succeeded = results.iter().any(|(_, res)| res.is_ok());
                    if !any_succeeded
                        && results.iter().any(|(_, res)| {
                            res.as_ref().is_err_and(|err| {
                                matches!(
                                    err.kind,
                                    vibex_backend::BackendErrorKind::Offline
                                        | vibex_backend::BackendErrorKind::Permission
                                        | vibex_backend::BackendErrorKind::Loading
                                )
                            })
                        })
                    {
                        return Err(list_err);
                    }
                    let (default_host_label, default_is_headless) = results
                        .iter()
                        .find_map(|(_, res)| {
                            res.as_ref()
                                .ok()
                                .map(|s| (s.authority_host_label.clone(), s.is_headless_server))
                        })
                        .unwrap_or_else(|| {
                            this.transport
                                .server_info()
                                .map(|info| {
                                    (
                                        info.server_display_name,
                                        info.server_kind == vibex_core::RemoteServerKind::Headless,
                                    )
                                })
                                .unwrap_or_default()
                        });
                    let mut statuses = Vec::with_capacity(results.len());
                    for (bot, res) in results {
                        match res {
                            Ok(mut status) => {
                                this.filter_fallback_dismissed_offers(&mut status);
                                statuses.push(status);
                            }
                            Err(_) => {
                                let expression = if bot.paused {
                                    vibex_core::BotExpressionState::Paused
                                } else {
                                    vibex_core::BotExpressionState::Idle
                                };
                                statuses.push(vibex_core::BotStatusSnapshot {
                                    bot,
                                    expression,
                                    active_workers: Vec::new(),
                                    managed_sessions: Vec::new(),
                                    needs_you: Vec::new(),
                                    pending_waits: Vec::new(),
                                    open_items: Vec::new(),
                                    unread_count: 0,
                                    first_look: None,
                                    authority_host_label: default_host_label.clone(),
                                    is_headless_server: default_is_headless,
                                    quota_resume_at_ms: None,
                                    pending_offers: Vec::new(),
                                });
                            }
                        }
                    }
                    Ok(statuses)
                }
            }
        })
    }

    fn list_needs_you(
        &self,
        bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotNeedsYouEntry>> {
        if bot_id.is_some() {
            return self.bot_rpc(vibex_core::RemoteBotAction::ListNeedsYou { bot_id });
        }
        let this = self.clone();
        Box::pin(async move {
            match this
                .bot_rpc::<Vec<vibex_core::BotNeedsYouEntry>>(
                    vibex_core::RemoteBotAction::ListNeedsYou { bot_id: None },
                )
                .await
            {
                Ok(entries) => Ok(entries),
                Err(list_err) => {
                    if matches!(
                        list_err.kind,
                        vibex_backend::BackendErrorKind::Offline
                            | vibex_backend::BackendErrorKind::Permission
                            | vibex_backend::BackendErrorKind::Unsupported
                            | vibex_backend::BackendErrorKind::Loading
                    ) {
                        return Err(list_err);
                    }
                    let bots = match this
                        .bot_rpc::<Vec<vibex_core::BotRecord>>(
                            vibex_core::RemoteBotAction::ListBots {
                                include_archived: false,
                            },
                        )
                        .await
                    {
                        Ok(bots) => bots,
                        Err(_) => return Err(list_err),
                    };
                    let active_bots: Vec<vibex_core::BotRecord> = bots
                        .into_iter()
                        .filter(|bot| bot.archived_at_ms.is_none())
                        .collect();
                    if active_bots.is_empty() {
                        return Ok(Vec::new());
                    }
                    let entry_futs = active_bots.into_iter().map(|bot| {
                        let client = this.clone();
                        async move {
                            client
                                .bot_rpc::<Vec<vibex_core::BotNeedsYouEntry>>(
                                    vibex_core::RemoteBotAction::ListNeedsYou {
                                        bot_id: Some(bot.id),
                                    },
                                )
                                .await
                        }
                    });
                    let results = futures_util::future::join_all(entry_futs).await;
                    let any_succeeded = results.iter().any(Result::is_ok);
                    if !any_succeeded
                        && results.iter().any(|res| {
                            res.as_ref().is_err_and(|err| {
                                matches!(
                                    err.kind,
                                    vibex_backend::BackendErrorKind::Offline
                                        | vibex_backend::BackendErrorKind::Permission
                                        | vibex_backend::BackendErrorKind::Loading
                                )
                            })
                        })
                    {
                        return Err(list_err);
                    }
                    let mut seen_ids = BTreeSet::new();
                    let mut entries = Vec::new();
                    for bot_entries in results.into_iter().flatten() {
                        for entry in bot_entries {
                            if seen_ids.insert(entry.id.clone()) {
                                entries.push(entry);
                            }
                        }
                    }
                    entries.sort_by_key(|entry| std::cmp::Reverse(entry.created_at_ms));
                    Ok(entries)
                }
            }
        })
    }

    fn mark_inbox_state(
        &self,
        bot_id: vibex_core::BotId,
        item_key: String,
        state: vibex_core::BotInboxMarkState,
    ) -> BackendFuture<'_, vibex_core::BotInboxMark> {
        self.bot_rpc(vibex_core::RemoteBotAction::MarkInboxState {
            bot_id,
            item_key,
            state,
        })
    }

    fn memory_snapshot(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, vibex_core::BotMemorySnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::MemorySnapshot { bot_id })
    }

    fn save_memory(
        &self,
        request: vibex_core::SaveBotMemoryRequest,
    ) -> BackendFuture<'_, vibex_core::BotMemoryJournalEntry> {
        self.bot_rpc(vibex_core::RemoteBotAction::SaveMemory(request))
    }

    fn forget_memory(
        &self,
        request: vibex_core::ForgetBotMemoryRequest,
    ) -> BackendFuture<'_, Option<vibex_core::BotMemoryJournalEntry>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ForgetMemory(request))
    }

    fn undo_memory(
        &self,
        bot_id: vibex_core::BotId,
        entry_id: String,
    ) -> BackendFuture<'_, vibex_core::BotMemoryJournalEntry> {
        self.bot_rpc(vibex_core::RemoteBotAction::UndoMemory { bot_id, entry_id })
    }

    fn resolve_soul_drift(
        &self,
        bot_id: vibex_core::BotId,
        resolution: vibex_core::BotSoulDriftResolution,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::ResolveSoulDrift { bot_id, resolution })
    }

    fn list_items(
        &self,
        bot_id: vibex_core::BotId,
        include_closed: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotItem>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListItems {
            bot_id,
            include_closed,
        })
    }

    fn snooze_item(
        &self,
        item_id: vibex_core::BotItemId,
        until_ms: i64,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        self.bot_rpc(vibex_core::RemoteBotAction::SnoozeItem { item_id, until_ms })
    }

    fn dismiss_item(
        &self,
        item_id: vibex_core::BotItemId,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        self.bot_rpc(vibex_core::RemoteBotAction::DismissItem { item_id })
    }

    fn accept_offer(
        &self,
        bot_id: vibex_core::BotId,
        offer_key: String,
        grant_project_id: Option<ProjectId>,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::AcceptOffer {
            bot_id,
            offer_key,
            grant_project_id,
        })
    }

    fn dismiss_offer(
        &self,
        bot_id: vibex_core::BotId,
        offer_key: String,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let this = self.clone();
        Box::pin(async move {
            match this
                .bot_rpc::<vibex_core::BotRecord>(vibex_core::RemoteBotAction::DismissOffer {
                    bot_id: bot_id.clone(),
                    offer_key: offer_key.clone(),
                })
                .await
            {
                Ok(bot) => Ok(bot),
                Err(err) if err.code == "remote_agent_payload_invalid" => {
                    // Older remote runtimes do not know `RemoteBotAction::DismissOffer` and
                    // reject it during `RemoteAgentRequest` deserialization. Fall back to
                    // clearing the legacy `offer:<id>` inbox mark (supported since Bot phase 1
                    // and honored by `pending_offers` filtering) and record it locally so
                    // even older runtimes do not resurrect the card on subsequent polls.
                    let trimmed = offer_key.trim();
                    if !trimmed.is_empty() {
                        this.bot_rpc::<vibex_core::BotInboxMark>(
                            vibex_core::RemoteBotAction::MarkInboxState {
                                bot_id: bot_id.clone(),
                                item_key: format!("offer:{trimmed}"),
                                state: vibex_core::BotInboxMarkState::Cleared,
                            },
                        )
                        .await?;
                        this.record_fallback_dismissed_offer(&bot_id, trimmed);
                    }
                    this.bot_rpc::<vibex_core::BotRecord>(vibex_core::RemoteBotAction::GetBot {
                        bot_id,
                    })
                    .await
                }
                Err(err) => Err(err),
            }
        })
    }

    fn list_waits(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, Vec<vibex_core::BotWait>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListWaits { bot_id })
    }

    fn cancel_wait(&self, wait_id: vibex_core::BotWaitId) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::CancelWait { wait_id })
    }

    fn hand_over_workspace(
        &self,
        request: vibex_core::HandOverWorkspaceRequest,
    ) -> BackendFuture<'_, vibex_core::HandOverWorkspaceResult> {
        self.bot_rpc(vibex_core::RemoteBotAction::HandOverWorkspace(Box::new(
            request,
        )))
    }

    fn hand_over_session(
        &self,
        request: vibex_core::HandOverSessionRequest,
    ) -> BackendFuture<'_, vibex_core::HandOverSessionResult> {
        self.bot_rpc(vibex_core::RemoteBotAction::HandOverSession(Box::new(
            request,
        )))
    }

    fn release_managed_session(
        &self,
        bot_id: vibex_core::BotId,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::BotManagedSessionRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ReleaseManagedSession { bot_id, session_id })
    }

    fn resume_managed_session(
        &self,
        bot_id: vibex_core::BotId,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotManagedSessionRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::ResumeManagedSession { bot_id, session_id })
    }

    fn list_managed_sessions(
        &self,
        bot_id: Option<vibex_core::BotId>,
        include_released: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotManagedSessionSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListManagedSessions {
            bot_id,
            include_released,
        })
    }

    fn update_item_status(
        &self,
        item_id: vibex_core::BotItemId,
        status: vibex_core::BotItemStatus,
        summary: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpdateItemStatus {
            item_id,
            status,
            summary,
        })
    }

    fn get_today_digest(
        &self,
        bot_id: Option<vibex_core::BotId>,
        window_hours: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::BotTodayDigest> {
        self.bot_rpc(vibex_core::RemoteBotAction::GetTodayDigest {
            bot_id,
            window_hours,
        })
    }

    fn run_tidy_up(
        &self,
        bot_id: vibex_core::BotId,
        proposal: vibex_core::BotTidyUpProposal,
    ) -> BackendFuture<'_, vibex_core::BotTidyUpOutcome> {
        self.bot_rpc(vibex_core::RemoteBotAction::RunTidyUp { bot_id, proposal })
    }

    fn list_suggestions(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotUpNextSuggestion>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListSuggestions { bot_id })
    }

    fn update_suggestion(
        &self,
        bot_id: vibex_core::BotId,
        suggestion_id: String,
        status: vibex_core::BotSuggestionStatus,
    ) -> BackendFuture<'_, vibex_core::BotUpNextSuggestion> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpdateSuggestion {
            bot_id,
            suggestion_id,
            status,
        })
    }

    fn ask_btw(
        &self,
        request: vibex_core::BotBtwRequest,
    ) -> BackendFuture<'_, vibex_core::BotBtwResponse> {
        self.bot_rpc(vibex_core::RemoteBotAction::AskBtw(request))
    }

    fn export_bundle(
        &self,
        bot_id: vibex_core::BotId,
        include_memory: bool,
    ) -> BackendFuture<'_, vibex_core::BotExportBundleResult> {
        self.bot_rpc(vibex_core::RemoteBotAction::ExportBundle {
            bot_id,
            include_memory,
        })
    }

    fn import_bundle(
        &self,
        archive_base64: String,
        name_override: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::ImportBundle {
            archive_base64,
            name_override,
        })
    }

    fn collaborate_between_bots(
        &self,
        request: vibex_core::BotPeerCollaborationRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerCollaborationOutcome> {
        self.bot_rpc(vibex_core::RemoteBotAction::CollaborateBetweenBots(request))
    }

    fn create_bot_room(
        &self,
        request: vibex_core::CreateBotRoomRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::CreateBotRoom(request))
    }

    fn update_bot_room(
        &self,
        request: vibex_core::UpdateBotRoomRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpdateBotRoom(request))
    }

    fn delete_bot_room(&self, room_id: String) -> BackendFuture<'_, ()> {
        self.bot_rpc(vibex_core::RemoteBotAction::DeleteBotRoom { room_id })
    }

    fn list_bot_rooms(&self) -> BackendFuture<'_, Vec<vibex_core::BotRoomRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotRooms)
    }

    fn list_bot_room_messages(
        &self,
        room_id: String,
        limit: Option<usize>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomMessage>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotRoomMessages { room_id, limit })
    }

    fn route_bot_room_message(
        &self,
        room_id: String,
        sender_label: String,
        text: String,
        peer_requested_bot_ids: Vec<vibex_core::BotId>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRouteOutcome> {
        self.bot_rpc(vibex_core::RemoteBotAction::RouteBotRoomMessage {
            room_id,
            sender_label,
            text,
            peer_requested_bot_ids,
        })
    }

    fn list_bot_routines(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::ScheduledTask>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotRoutines { bot_id })
    }

    fn create_bot_routine(
        &self,
        request: vibex_core::CreateBotRoutineRequest,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        self.bot_rpc(vibex_core::RemoteBotAction::CreateBotRoutine(request))
    }

    fn set_bot_routine_paused(
        &self,
        task_id: vibex_core::ScheduledTaskId,
        paused: bool,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        self.bot_rpc(vibex_core::RemoteBotAction::SetBotRoutinePaused { task_id, paused })
    }

    fn delete_bot_routine(
        &self,
        task_id: vibex_core::ScheduledTaskId,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        self.bot_rpc(vibex_core::RemoteBotAction::DeleteBotRoutine { task_id })
    }

    fn run_dream_distillation(
        &self,
        bot_id: vibex_core::BotId,
        apply_immediately: bool,
    ) -> BackendFuture<'_, vibex_core::BotDreamReport> {
        self.bot_rpc(vibex_core::RemoteBotAction::RunDreamDistillation {
            bot_id,
            apply_immediately,
        })
    }

    fn list_peer_instances(&self) -> BackendFuture<'_, Vec<vibex_core::PeerInstanceSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListPeerInstances)
    }

    fn upsert_peer_instance(
        &self,
        request: vibex_core::UpsertPeerInstanceRequest,
    ) -> BackendFuture<'_, vibex_core::PeerInstanceRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpsertPeerInstance(request))
    }

    fn remove_peer_instance(&self, instance_id: String) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::RemovePeerInstance { instance_id })
    }

    fn list_remote_grants(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteGrant>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListRemoteGrants { bot_id })
    }

    fn set_remote_grant(
        &self,
        request: vibex_core::SetBotRemoteGrantRequest,
    ) -> BackendFuture<'_, vibex_core::BotRemoteGrant> {
        self.bot_rpc(vibex_core::RemoteBotAction::SetRemoteGrant(request))
    }

    fn remove_remote_grant(&self, grant_id: String) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::RemoveRemoteGrant { grant_id })
    }

    fn set_bot_peer_link_preset(
        &self,
        bot_id: vibex_core::BotId,
        preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::SetBotPeerLinkPreset { bot_id, preset })
    }

    fn list_bot_peer_link_overrides(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerLinkOverride>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotPeerLinkOverrides { bot_id })
    }

    fn upsert_bot_peer_link_override(
        &self,
        request: vibex_core::UpsertBotPeerLinkOverrideRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerLinkOverride> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpsertBotPeerLinkOverride(
            request,
        ))
    }

    fn remove_bot_peer_link_override(
        &self,
        bot_id: vibex_core::BotId,
        instance_id: String,
    ) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::RemoveBotPeerLinkOverride {
            bot_id,
            instance_id,
        })
    }

    fn list_peer_inbound_collaborations(
        &self,
        bot_id: vibex_core::BotId,
        include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerInboundCollaborationRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListPeerInboundCollaborations {
            bot_id,
            include_terminal,
        })
    }

    fn resolve_peer_inbound_collaboration(
        &self,
        collaboration_id: String,
        action: vibex_core::ResolvePeerInboundAction,
    ) -> BackendFuture<'_, vibex_core::BotPeerInboundCollaborationRecord> {
        self.bot_rpc(
            vibex_core::RemoteBotAction::ResolvePeerInboundCollaboration {
                collaboration_id,
                action,
            },
        )
    }

    fn cancel_peer_collaboration(
        &self,
        delegation_id: String,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::CancelPeerCollaboration { delegation_id })
    }

    fn approve_outbound_peer_consensus(
        &self,
        delegation_id: String,
        approved: bool,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::ApproveOutboundPeerConsensus {
            delegation_id,
            approved,
        })
    }

    fn promote_peer_collaboration_to_room(
        &self,
        delegation_id: String,
        title: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        self.bot_rpc(
            vibex_core::RemoteBotAction::PromotePeerCollaborationToRoom {
                delegation_id,
                title,
            },
        )
    }

    fn list_bot_room_shared_items(
        &self,
        room_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomSharedItemRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotRoomSharedItems { room_id })
    }

    fn upsert_bot_room_shared_item(
        &self,
        request: vibex_core::UpsertBotRoomSharedItemRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomSharedItemRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpsertBotRoomSharedItem(
            request,
        ))
    }

    fn delete_bot_room_shared_item(
        &self,
        room_id: String,
        item_id: String,
    ) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::DeleteBotRoomSharedItem { room_id, item_id })
    }

    fn list_remote_delegations(
        &self,
        bot_id: Option<vibex_core::BotId>,
        include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteDelegationRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListRemoteDelegations {
            bot_id,
            include_terminal,
        })
    }

    fn resolve_remote_approval(
        &self,
        local_approval_id: String,
        response: vibex_core::PermissionResponseKind,
        note: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRemoteApprovalRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::ResolveRemoteApproval {
            local_approval_id,
            response,
            note,
        })
    }

    fn read_remote_delegation_timeline(
        &self,
        delegation_id: String,
        after_sequence: Option<i64>,
        limit: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::TimelinePage> {
        self.bot_rpc(vibex_core::RemoteBotAction::ReadRemoteDelegationTimeline {
            delegation_id,
            after_sequence,
            limit,
        })
    }

    fn list_remote_discoverable_peer_bots(
        &self,
        instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::DiscoverablePeerBotSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListRemoteDiscoverablePeerBots { instance_id })
    }

    fn list_peer_workspaces(
        &self,
        instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerWorkspaceSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListPeerWorkspaces { instance_id })
    }

    fn probe_bot_live_capabilities(
        &self,
    ) -> BackendFuture<'_, vibex_core::BotLivePlatformCapabilities> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotProbeCapabilities)
    }

    fn get_bot_live_snapshot(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::BotLiveCoPilotSnapshot>> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotGetSnapshot)
    }

    fn start_bot_live_copilot(
        &self,
        request: vibex_core::StartBotLiveCoPilotRequest,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotStart(Box::new(
            request,
        )))
    }

    fn stop_bot_live_copilot(
        &self,
        reason: Option<String>,
    ) -> BackendFuture<'_, Option<vibex_core::BotLiveSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotStop { reason })
    }

    fn send_bot_live_text(&self, text: String) -> BackendFuture<'_, ()> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotSendText { text })
    }

    fn set_bot_live_mode(
        &self,
        mode: vibex_core::BotLiveCoPilotMode,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotSetMode { mode })
    }

    fn set_bot_live_capture_scope(
        &self,
        capture_scope: vibex_core::BotLiveCaptureScope,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotSetCaptureScope { capture_scope })
    }

    fn set_bot_live_muted(
        &self,
        muted: bool,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotSetMuted { muted })
    }

    fn pause_bot_live_copilot(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotPause)
    }

    fn resume_bot_live_copilot(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotResume)
    }

    fn hard_stop_bot_live_copilot(
        &self,
        reason: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotHardStop { reason })
    }

    fn resolve_bot_live_confirm(
        &self,
        request_id: String,
        approved: bool,
        source: vibex_core::BotLiveConfirmSource,
    ) -> BackendFuture<'_, vibex_core::BotLiveConfirmResolution> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotResolveConfirm {
            request_id,
            approved,
            source,
        })
    }

    fn set_bot_live_confirm_hover(&self, hovered: bool) -> BackendFuture<'_, ()> {
        let fut = self.bot_rpc::<serde_json::Value>(
            vibex_core::RemoteBotAction::LiveCoPilotSetConfirmHover { hovered },
        );
        Box::pin(async move {
            let _ = fut.await?;
            Ok(())
        })
    }

    fn ingest_bot_live_pointer_click(&self, x: f64, y: f64) -> BackendFuture<'_, ()> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotIngestPointerClick { x, y })
    }

    fn ingest_bot_live_circle_region(
        &self,
        rect: vibex_core::ComputerRect,
    ) -> BackendFuture<'_, vibex_core::DeicticPointerContext> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotIngestCircleRegion { rect })
    }

    fn replay_bot_live_demo(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotReplayDemo)
    }

    fn save_bot_live_demo(
        &self,
        topic: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotSaveDemo { topic })
    }

    fn clear_bot_live_demo(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        self.bot_rpc(vibex_core::RemoteBotAction::LiveCoPilotClearDemo)
    }

    fn list_bot_workspace_files(
        &self,
        bot_id: vibex_core::BotId,
        relative_dir: Option<String>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotWorkspaceFileEntry>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListBotWorkspaceFiles {
            bot_id,
            relative_dir,
        })
    }

    fn read_bot_workspace_file(
        &self,
        bot_id: vibex_core::BotId,
        relative_path: String,
        max_bytes: Option<usize>,
    ) -> BackendFuture<'_, String> {
        self.bot_rpc(vibex_core::RemoteBotAction::ReadBotWorkspaceFile {
            bot_id,
            relative_path,
            max_bytes,
        })
    }

    fn read_bot_doc(
        &self,
        bot_id: vibex_core::BotId,
        doc: vibex_core::BotDocKind,
    ) -> BackendFuture<'_, vibex_core::BotDocReadResponse> {
        self.bot_rpc(vibex_core::RemoteBotAction::ReadBotDoc {
            bot_id,
            target: doc,
        })
    }

    fn write_bot_doc(
        &self,
        bot_id: vibex_core::BotId,
        doc: vibex_core::BotDocKind,
        content: String,
    ) -> BackendFuture<'_, vibex_core::BotDocWriteResponse> {
        self.bot_rpc(vibex_core::RemoteBotAction::WriteBotDoc {
            bot_id,
            target: doc,
            content,
        })
    }

    fn run_bot_routine_now(
        &self,
        bot_id: vibex_core::BotId,
        task_id: vibex_core::ScheduledTaskId,
    ) -> BackendFuture<'_, ()> {
        let fut =
            self.bot_rpc::<bool>(vibex_core::RemoteBotAction::RunBotRoutineNow { bot_id, task_id });
        Box::pin(async move {
            let _ = fut.await?;
            Ok(())
        })
    }

    fn list_peer_direct_messages(
        &self,
        instance_id: String,
        remote_bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerDirectChatMessage>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListPeerDirectMessages {
            instance_id,
            remote_bot_id,
        })
    }

    fn send_peer_direct_message(
        &self,
        request: vibex_core::SendPeerDirectChatRequest,
    ) -> BackendFuture<'_, vibex_core::PeerDirectChatMessage> {
        self.bot_rpc(vibex_core::RemoteBotAction::SendPeerDirectMessage(request))
    }

    fn clear_peer_direct_messages(
        &self,
        instance_id: String,
        remote_bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, usize> {
        self.bot_rpc(vibex_core::RemoteBotAction::ClearPeerDirectMessages {
            instance_id,
            remote_bot_id,
        })
    }

    fn list_inbound_peer_links(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::InboundPeerLinkSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListInboundPeerLinks)
    }

    fn push_reciprocal_peer_link(
        &self,
        instance_id: String,
        pairing_link: String,
        sender_display_name: Option<String>,
        default_preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::PushReciprocalPeerLink {
            instance_id,
            pairing_link,
            sender_display_name,
            default_preset,
        })
    }

    fn list_cloud_assistant_connectors(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConnectorSummary>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListCloudAssistantConnectors)
    }

    fn list_cloud_assistant_accounts(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantAccountView>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListCloudAssistantAccounts)
    }

    fn connect_cloud_assistant(
        &self,
        request: vibex_core::CloudAssistantConnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantConnectResult> {
        self.bot_rpc(vibex_core::RemoteBotAction::ConnectCloudAssistant(
            Box::new(request),
        ))
    }

    fn reconnect_cloud_assistant(
        &self,
        request: vibex_core::CloudAssistantReconnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        self.bot_rpc(vibex_core::RemoteBotAction::ReconnectCloudAssistant(
            Box::new(request),
        ))
    }

    fn disconnect_cloud_assistant(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, bool> {
        self.bot_rpc(vibex_core::RemoteBotAction::DisconnectCloudAssistant { account_id })
    }

    fn update_cloud_assistant_account(
        &self,
        request: vibex_core::CloudAssistantAccountUpdateRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        self.bot_rpc(vibex_core::RemoteBotAction::UpdateCloudAssistantAccount(
            Box::new(request),
        ))
    }

    fn list_cloud_assistant_conversations(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConversationView>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListCloudAssistantConversations { account_id })
    }

    fn open_cloud_assistant_conversation(
        &self,
        request: vibex_core::CloudAssistantOpenConversationRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantOpenConversationResult> {
        self.bot_rpc(vibex_core::RemoteBotAction::OpenCloudAssistantConversation(
            Box::new(request),
        ))
    }

    fn retry_cloud_assistant_sync(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        self.bot_rpc(vibex_core::RemoteBotAction::RetryCloudAssistantSync { account_id })
    }

    fn cancel_cloud_assistant_turn(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
        session_id: Option<vibex_core::VibexSessionId>,
    ) -> BackendFuture<'_, ()> {
        let fut = self.bot_rpc::<serde_json::Value>(
            vibex_core::RemoteBotAction::CancelCloudAssistantTurn {
                account_id,
                session_id,
            },
        );
        Box::pin(async move {
            let _ = fut.await?;
            Ok(())
        })
    }

    fn list_cloud_assistant_handoffs(
        &self,
        bot_id: Option<vibex_core::BotId>,
        active_only: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffRecord>> {
        self.bot_rpc(vibex_core::RemoteBotAction::ListCloudAssistantHandoffs {
            bot_id,
            active_only,
        })
    }

    fn resolve_cloud_assistant_approval(
        &self,
        request: vibex_core::CloudAssistantResolveApprovalRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantApprovalTicket> {
        self.bot_rpc(vibex_core::RemoteBotAction::ResolveCloudAssistantApproval(
            Box::new(request),
        ))
    }

    fn resolve_cloud_assistant_handoff_consent(
        &self,
        request: vibex_core::CloudAssistantResolveHandoffConsentRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        self.bot_rpc(
            vibex_core::RemoteBotAction::ResolveCloudAssistantHandoffConsent(Box::new(request)),
        )
    }

    fn cancel_cloud_assistant_handoff(
        &self,
        handoff_id: String,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        self.bot_rpc(vibex_core::RemoteBotAction::CancelCloudAssistantHandoff { handoff_id })
    }

    fn list_cloud_assistant_handoff_grants(
        &self,
        target_account_id: Option<vibex_core::CloudAssistantAccountId>,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffGrant>> {
        self.bot_rpc(
            vibex_core::RemoteBotAction::ListCloudAssistantHandoffGrants { target_account_id },
        )
    }

    fn update_cloud_assistant_handoff_grant(
        &self,
        request: vibex_core::CloudAssistantHandoffGrantRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffGrant> {
        self.bot_rpc(
            vibex_core::RemoteBotAction::UpdateCloudAssistantHandoffGrant(Box::new(request)),
        )
    }
}

impl WebRemoteBackend {
    fn forge_rpc<T: DeserializeOwned + Send + 'static>(
        &self,
        action: vibex_core::RemoteForgeAction,
    ) -> BackendFuture<'_, T> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::ForgeRpc(vibex_core::RemoteForgeRpcRequest {
                auth: this.auth(),
                request: action,
            });
            let response = this
                .rpc_response(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            // Actions returning `()` (e.g. SetFileViewed, TeardownPrPreview) or `Option::None`
            // serialize to JSON `null`, which serde decodes into `RemoteRpcResponseV2::payload = None`.
            decode::<T>(response.payload.unwrap_or(serde_json::Value::Null))
        })
    }
}

impl vibex_backend::ForgeBackend for WebRemoteBackend {
    fn probe_readiness(
        &self,
        workspace_id: vibex_core::WorkspaceId,
    ) -> BackendFuture<
        '_,
        (
            vibex_core::ForgeReadiness,
            vibex_core::ForgeCapabilities,
            Option<vibex_core::ForgeRepoRef>,
        ),
    > {
        self.forge_rpc(vibex_core::RemoteForgeAction::ProbeReadiness { workspace_id })
    }

    fn bind_workspace_account(
        &self,
        workspace_id: vibex_core::WorkspaceId,
        account_login: Option<String>,
    ) -> BackendFuture<'_, vibex_core::ForgeWorkspaceBinding> {
        self.forge_rpc(vibex_core::RemoteForgeAction::BindWorkspaceAccount {
            workspace_id,
            account_login,
        })
    }

    fn discover_conventions(
        &self,
        workspace_id: vibex_core::WorkspaceId,
        changed_paths: Vec<String>,
    ) -> BackendFuture<'_, vibex_core::ForgeRepoConventions> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DiscoverConventions {
            workspace_id,
            changed_paths,
        })
    }

    fn get_branch_status(
        &self,
        workspace_id: vibex_core::WorkspaceId,
        branch_override: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BranchForgeStatus> {
        self.forge_rpc(vibex_core::RemoteForgeAction::GetBranchStatus {
            workspace_id,
            branch_override,
        })
    }

    fn list_change_requests(
        &self,
        query: vibex_core::ChangeRequestListQuery,
    ) -> BackendFuture<'_, vibex_core::ChangeRequestPage> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListChangeRequests { query })
    }

    fn get_change_request_detail(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
    ) -> BackendFuture<'_, vibex_core::ChangeRequestDetail> {
        self.forge_rpc(vibex_core::RemoteForgeAction::GetChangeRequestDetail {
            workspace_id,
            repo,
            number,
        })
    }

    fn get_change_request_diff(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
        head_sha: Option<String>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeDiffFile>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::GetChangeRequestDiff {
            workspace_id,
            repo,
            number,
            head_sha,
        })
    }

    fn list_issues(
        &self,
        query: vibex_core::IssueListQuery,
    ) -> BackendFuture<'_, vibex_core::IssuePage> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListIssues { query })
    }

    fn get_issue_detail(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
    ) -> BackendFuture<'_, vibex_core::ForgeIssueDetail> {
        self.forge_rpc(vibex_core::RemoteForgeAction::GetIssueDetail {
            workspace_id,
            repo,
            number,
        })
    }

    fn list_ci_runs(
        &self,
        query: vibex_core::CiRunListQuery,
    ) -> BackendFuture<'_, vibex_core::CiRunPage> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListCiRuns { query })
    }

    fn list_ci_run_jobs(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCiJob>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListCiRunJobs {
            workspace_id,
            repo,
            run_id,
        })
    }

    fn get_failed_log_tail(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
        max_bytes: usize,
    ) -> BackendFuture<'_, vibex_core::RedactedLogTail> {
        self.forge_rpc(vibex_core::RemoteForgeAction::GetFailedLogTail {
            workspace_id,
            repo,
            run_id,
            max_bytes,
        })
    }

    fn list_releases(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeReleaseSummary>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListReleases {
            workspace_id,
            repo,
            limit,
        })
    }

    fn get_release(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        tag_name: String,
    ) -> BackendFuture<'_, vibex_core::ForgeReleaseDetail> {
        self.forge_rpc(vibex_core::RemoteForgeAction::GetRelease {
            workspace_id,
            repo,
            tag_name,
        })
    }

    fn create_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::CreateChangeRequest {
            idempotency_key,
            input,
        })
    }

    fn submit_review(
        &self,
        idempotency_key: String,
        input: vibex_core::SubmitReviewInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SubmitReview {
            idempotency_key,
            input,
        })
    }

    fn reply_review_thread(
        &self,
        idempotency_key: String,
        input: vibex_core::ReplyReviewThreadInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ReplyReviewThread {
            idempotency_key,
            input,
        })
    }

    fn set_review_thread_resolved(
        &self,
        idempotency_key: String,
        input: vibex_core::SetReviewThreadResolvedInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SetReviewThreadResolved {
            idempotency_key,
            input,
        })
    }

    fn merge_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::MergeChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::MergeChangeRequest {
            idempotency_key,
            input,
        })
    }

    fn post_comment(
        &self,
        idempotency_key: String,
        input: vibex_core::PostCommentInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::PostComment {
            idempotency_key,
            input,
        })
    }

    fn create_issue(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateIssueInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::CreateIssue {
            idempotency_key,
            input,
        })
    }

    fn update_forge_entity(
        &self,
        idempotency_key: String,
        input: vibex_core::UpdateForgeEntityInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::UpdateForgeEntity {
            idempotency_key,
            input,
        })
    }

    fn set_issue_state(
        &self,
        idempotency_key: String,
        input: vibex_core::SetIssueStateInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SetIssueState {
            idempotency_key,
            input,
        })
    }

    fn update_project_item_status(
        &self,
        idempotency_key: String,
        input: vibex_core::UpdateProjectItemStatusInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::UpdateProjectItemStatus {
            idempotency_key,
            input,
        })
    }

    fn add_project_draft_issue(
        &self,
        idempotency_key: String,
        input: vibex_core::AddProjectDraftIssueInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::AddProjectDraftIssue {
            idempotency_key,
            input,
        })
    }

    fn rerun_ci(
        &self,
        idempotency_key: String,
        input: vibex_core::RerunCiInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::RerunCi {
            idempotency_key,
            input,
        })
    }

    fn add_review_draft(
        &self,
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        line_number: Option<u32>,
        side: Option<String>,
        body: String,
    ) -> BackendFuture<'_, vibex_core::ForgeReviewDraft> {
        self.forge_rpc(vibex_core::RemoteForgeAction::AddReviewDraft {
            repo_key,
            pr_number,
            head_sha,
            file_path,
            line_number,
            side,
            body,
        })
    }

    fn list_review_drafts(
        &self,
        repo_key: String,
        pr_number: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeReviewDraft>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListReviewDrafts {
            repo_key,
            pr_number,
        })
    }

    fn delete_review_draft(&self, draft_id: String) -> BackendFuture<'_, bool> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DeleteReviewDraft { draft_id })
    }

    fn set_file_viewed(
        &self,
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        viewed: bool,
    ) -> BackendFuture<'_, ()> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SetFileViewed {
            repo_key,
            pr_number,
            head_sha,
            file_path,
            viewed,
        })
    }

    fn link_session(
        &self,
        input: vibex_core::LinkSessionForgeInput,
    ) -> BackendFuture<'_, vibex_core::SessionForgeLink> {
        self.forge_rpc(vibex_core::RemoteForgeAction::LinkSession { input })
    }

    fn list_session_links(
        &self,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::SessionForgeLink>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListSessionLinks { session_id })
    }

    fn dismiss_session_link(&self, link_id: String) -> BackendFuture<'_, bool> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DismissSessionLink { link_id })
    }

    fn list_pending_cleanup_offers(&self) -> BackendFuture<'_, Vec<vibex_core::MergeCleanupOffer>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListPendingCleanupOffers)
    }

    fn decide_cleanup_offer(
        &self,
        input: vibex_core::MergeCleanupDecisionInput,
    ) -> BackendFuture<'_, vibex_core::MergeCleanupOffer> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DecideCleanupOffer { input })
    }

    fn dispatch_issue_to_bot(
        &self,
        input: vibex_core::DispatchIssueToBotInput,
    ) -> BackendFuture<'_, vibex_core::DispatchedBotItemSummary> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DispatchIssueToBot { input })
    }

    fn list_project_boards(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeProjectBoard>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListProjectBoards {
            workspace_id,
            repo,
            limit,
        })
    }

    fn close_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::CloseChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::CloseChangeRequest {
            idempotency_key,
            input,
        })
    }

    fn preview_pr(
        &self,
        input: vibex_core::PreviewPrInput,
    ) -> BackendFuture<'_, vibex_core::PreviewPrOutcome> {
        self.forge_rpc(vibex_core::RemoteForgeAction::PreviewPr { input })
    }

    fn teardown_pr_preview(
        &self,
        input: vibex_core::TeardownPrPreviewInput,
    ) -> BackendFuture<'_, ()> {
        self.forge_rpc(vibex_core::RemoteForgeAction::TeardownPrPreview { input })
    }

    fn reconcile_unknown_ledger(
        &self,
    ) -> BackendFuture<'_, vibex_core::ForgeLedgerReconcileSummary> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ReconcileUnknownLedger)
    }

    fn list_repo_labels(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeRepoLabel>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListRepoLabels { workspace_id, repo })
    }

    fn add_reaction(
        &self,
        idempotency_key: String,
        input: vibex_core::AddForgeReactionInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::AddReaction {
            idempotency_key,
            input,
        })
    }

    fn list_repo_stewards(&self) -> BackendFuture<'_, Vec<vibex_core::RepoStewardBinding>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListRepoStewards)
    }

    fn bind_repo_steward(
        &self,
        input: vibex_core::BindRepoStewardInput,
    ) -> BackendFuture<'_, vibex_core::BindRepoStewardOutcome> {
        self.forge_rpc(vibex_core::RemoteForgeAction::BindRepoSteward { input })
    }

    fn unbind_repo_steward(&self, repo_key: String) -> BackendFuture<'_, bool> {
        self.forge_rpc(vibex_core::RemoteForgeAction::UnbindRepoSteward { repo_key })
    }

    fn set_repo_steward_enabled(
        &self,
        repo_key: String,
        enabled: bool,
    ) -> BackendFuture<'_, Option<vibex_core::RepoStewardBinding>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SetRepoStewardEnabled { repo_key, enabled })
    }

    fn set_bot_repo_grant(
        &self,
        input: vibex_core::SetBotRepoGrantInput,
    ) -> BackendFuture<'_, vibex_core::BotForgeRepoGrant> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SetBotRepoGrant { input })
    }

    fn list_bot_repo_grants(
        &self,
        bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotForgeRepoGrant>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListBotRepoGrants { bot_id })
    }

    fn list_automation_runs(
        &self,
        repo_key: Option<String>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeAutomationRun>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListAutomationRuns { repo_key, limit })
    }

    fn run_ai_pr_review(
        &self,
        input: vibex_core::RunAiPrReviewInput,
    ) -> BackendFuture<'_, vibex_core::AiPrReviewOutcome> {
        self.forge_rpc(vibex_core::RemoteForgeAction::RunAiPrReview { input })
    }

    fn draft_change_request_description(
        &self,
        input: vibex_core::DraftChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::DraftChangeRequestOutcome> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DraftChangeRequestDescription { input })
    }

    fn list_github_app_profiles(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeGitHubAppProfile>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListGitHubAppProfiles)
    }

    fn save_github_app_profile(
        &self,
        input: vibex_core::SaveForgeGitHubAppProfileInput,
    ) -> BackendFuture<'_, vibex_core::SaveForgeGitHubAppProfileOutcome> {
        self.forge_rpc(vibex_core::RemoteForgeAction::SaveGitHubAppProfile { input })
    }

    fn delete_github_app_profile(&self, profile_id: String) -> BackendFuture<'_, bool> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DeleteGitHubAppProfile { profile_id })
    }

    fn resolve_github_app_installation(
        &self,
        profile_id: String,
        repo: vibex_core::ForgeRepoRef,
    ) -> BackendFuture<'_, vibex_core::ResolveGitHubAppInstallationOutcome> {
        self.forge_rpc(
            vibex_core::RemoteForgeAction::ResolveGitHubAppInstallation { profile_id, repo },
        )
    }

    fn list_steward_workflows(
        &self,
        repo_key: Option<String>,
        active_only: bool,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeStewardWorkflow>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListStewardWorkflows {
            repo_key,
            active_only,
            limit,
        })
    }

    fn list_workflows(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeWorkflowDefinition>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListWorkflows { workspace_id, repo })
    }

    fn dispatch_workflow(
        &self,
        idempotency_key: String,
        input: vibex_core::DispatchWorkflowInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::DispatchWorkflow {
            idempotency_key,
            input,
        })
    }

    fn cancel_ci_run(
        &self,
        idempotency_key: String,
        input: vibex_core::CancelCiRunInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::CancelCiRun {
            idempotency_key,
            input,
        })
    }

    fn list_check_annotations(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCheckAnnotation>> {
        self.forge_rpc(vibex_core::RemoteForgeAction::ListCheckAnnotations {
            workspace_id,
            repo,
            run_id,
        })
    }

    fn triage_ci_run(
        &self,
        input: vibex_core::TriageCiRunInput,
    ) -> BackendFuture<'_, vibex_core::CiTriageOutcome> {
        self.forge_rpc(vibex_core::RemoteForgeAction::TriageCiRun { input })
    }

    fn create_release_draft(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateReleaseDraftInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        self.forge_rpc(vibex_core::RemoteForgeAction::CreateReleaseDraft {
            idempotency_key,
            input,
        })
    }
}

impl WebRemoteBackend {
    fn plugin_rpc<T: DeserializeOwned + Send + 'static>(
        &self,
        action: vibex_core::RemotePluginAction,
    ) -> BackendFuture<'_, T> {
        let this = self.clone();
        Box::pin(async move {
            let payload = RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                auth: this.auth(),
                request: action,
            });
            let response = this
                .rpc_response(
                    RemoteOperationKind::AgentSession,
                    payload,
                    None,
                    None,
                    vibex_core::RemoteTimeoutClass::LongRunning,
                )
                .await?;
            decode::<T>(response.payload.unwrap_or(serde_json::Value::Null))
        })
    }
}

impl vibex_backend::PluginBackend for WebRemoteBackend {
    fn list_installed_plugins(&self) -> BackendFuture<'_, vibex_core::PluginInstalledListResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ListInstalled)
    }

    fn get_plugin_detail(
        &self,
        request: vibex_core::PluginDetailRequest,
    ) -> BackendFuture<'_, vibex_core::PluginDetailResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::GetDetail { request })
    }

    fn set_plugin_enabled(
        &self,
        request: MutationRequest<vibex_core::PluginSetEnabledRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetEnabled {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn set_plugin_settings(
        &self,
        request: MutationRequest<vibex_core::PluginSettingsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetSettings {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn set_plugin_secret(
        &self,
        request: MutationRequest<vibex_core::PluginSecretSetRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginSecretStatus> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetSecret {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn set_plugin_permissions(
        &self,
        request: MutationRequest<vibex_core::PluginPermissionsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetPermissions {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn set_plugin_auto_update(
        &self,
        request: MutationRequest<vibex_core::PluginAutoUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetAutoUpdate {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn set_plugin_tools_exposed(
        &self,
        request: MutationRequest<vibex_core::PluginToolsExposedRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetToolsExposed {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn mark_plugins_kept(
        &self,
        request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, ()> {
        self.plugin_rpc(vibex_core::RemotePluginAction::MarkKept {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn batch_disable_plugins(
        &self,
        request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginBatchResult> {
        self.plugin_rpc(vibex_core::RemotePluginAction::BatchDisable {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn batch_uninstall_plugins(
        &self,
        request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginBatchResult> {
        self.plugin_rpc(vibex_core::RemotePluginAction::BatchUninstall {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn search_plugin_market(
        &self,
        request: vibex_core::PluginMarketSearchRequest,
    ) -> BackendFuture<'_, vibex_core::PluginMarketSearchResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SearchMarket { request })
    }

    fn get_plugin_market_detail(
        &self,
        request: vibex_core::PluginMarketDetailRequest,
    ) -> BackendFuture<'_, vibex_core::PluginMarketDetail> {
        self.plugin_rpc(vibex_core::RemotePluginAction::GetMarketDetail { request })
    }

    fn get_plugin_market_icon(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::MarketIcon> {
        self.plugin_rpc(vibex_core::RemotePluginAction::GetMarketIcon { plugin_id })
    }

    fn inspect_plugin_install(
        &self,
        request: vibex_core::PluginInstallInspectRequest,
    ) -> BackendFuture<'_, vibex_core::PluginInstallPlan> {
        self.plugin_rpc(vibex_core::RemotePluginAction::InspectInstall { request })
    }

    fn install_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginInstallRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::Install {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn check_plugin_updates(&self) -> BackendFuture<'_, vibex_core::PluginUpdateCheckResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::CheckUpdates)
    }

    fn update_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::Update {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn switch_plugin_version(
        &self,
        request: MutationRequest<vibex_core::PluginSwitchVersionRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SwitchVersion {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn pin_plugin_version(
        &self,
        request: MutationRequest<vibex_core::PluginPinVersionRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::PinVersion {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn uninstall_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginUninstallRequest>,
    ) -> BackendFuture<'_, ()> {
        self.plugin_rpc(vibex_core::RemotePluginAction::Uninstall {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn check_local_plugin(
        &self,
        request: vibex_core::PluginLocalCheckRequest,
    ) -> BackendFuture<'_, vibex_core::PluginCheckReport> {
        self.plugin_rpc(vibex_core::RemotePluginAction::CheckLocal { request })
    }

    fn attach_local_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginLocalAttachRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::AttachLocal {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn preview_plugin_theme(
        &self,
        request: vibex_core::PluginThemePreviewRequest,
    ) -> BackendFuture<'_, vibex_core::PluginThemePreviewPayload> {
        self.plugin_rpc(vibex_core::RemotePluginAction::PreviewTheme { request })
    }

    fn get_publisher_account(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::PluginPublisherAccount>> {
        self.plugin_rpc(vibex_core::RemotePluginAction::GetPublisherAccount)
    }

    fn start_publisher_device_auth(
        &self,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthChallenge> {
        self.plugin_rpc(vibex_core::RemotePluginAction::StartPublisherDeviceAuth)
    }

    fn poll_publisher_device_auth(
        &self,
        request: vibex_core::PluginPublisherDeviceAuthPollRequest,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthStatus> {
        self.plugin_rpc(vibex_core::RemotePluginAction::PollPublisherDeviceAuth { request })
    }

    fn sign_out_publisher(&self, request: MutationRequest<()>) -> BackendFuture<'_, ()> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SignOutPublisher {
            idempotency_key: request.idempotency_key,
        })
    }

    fn list_my_published_plugins(&self) -> BackendFuture<'_, vibex_core::PublishedPluginsResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ListMyPublished)
    }

    fn publish_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginPublishRequest>,
    ) -> BackendFuture<'_, vibex_core::PublishedPluginVersion> {
        self.plugin_rpc(vibex_core::RemotePluginAction::Publish {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn set_published_visibility(
        &self,
        request: MutationRequest<vibex_core::PluginVisibilityRequest>,
    ) -> BackendFuture<'_, vibex_core::PublishedPluginSummary> {
        self.plugin_rpc(vibex_core::RemotePluginAction::SetPublishedVisibility {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn withdraw_published_version(
        &self,
        request: MutationRequest<vibex_core::PluginWithdrawVersionRequest>,
    ) -> BackendFuture<'_, ()> {
        self.plugin_rpc(vibex_core::RemotePluginAction::WithdrawPublishedVersion {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn fetch_plugin_ui_bundle(
        &self,
        request: vibex_core::PluginUiBundleRequest,
    ) -> BackendFuture<'_, vibex_core::PluginUiBundleBytes> {
        self.plugin_rpc(vibex_core::RemotePluginAction::FetchUiBundle { request })
    }

    fn scaffold_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginScaffoldRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginScaffoldResult> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ScaffoldPlugin {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn install_plugin_archive_bytes(
        &self,
        request: MutationRequest<vibex_core::PluginInstallArchiveBytesRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        self.plugin_rpc(vibex_core::RemotePluginAction::InstallArchiveBytes {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn list_enabled_plugin_themes(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::PluginEnabledThemePayload>> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ListEnabledThemes)
    }

    fn get_plugin_oauth_status(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthStatus> {
        self.plugin_rpc(vibex_core::RemotePluginAction::GetOAuthStatus { plugin_id })
    }

    fn prepare_plugin_oauth_connect(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthConnectParams> {
        self.plugin_rpc(vibex_core::RemotePluginAction::PrepareOAuthConnect { plugin_id })
    }

    fn exchange_plugin_oauth_code(
        &self,
        request: MutationRequest<vibex_core::PluginOAuthCodeExchangeRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthStatus> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ExchangeOAuthCode {
            request: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn connect_plugin_oauth_client_credentials(
        &self,
        request: MutationRequest<vibex_core::PluginId>,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthStatus> {
        self.plugin_rpc(
            vibex_core::RemotePluginAction::ConnectOAuthClientCredentials {
                plugin_id: request.payload,
                idempotency_key: request.idempotency_key,
            },
        )
    }

    fn start_plugin_oauth_device_flow(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthDeviceAuthStart> {
        self.plugin_rpc(vibex_core::RemotePluginAction::StartOAuthDeviceFlow { plugin_id })
    }

    fn poll_plugin_oauth_device_flow(
        &self,
        device_code_id: String,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthStatus> {
        self.plugin_rpc(vibex_core::RemotePluginAction::PollOAuthDeviceFlow { device_code_id })
    }

    fn clear_plugin_oauth_tokens(
        &self,
        request: MutationRequest<vibex_core::PluginId>,
    ) -> BackendFuture<'_, ()> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ClearOAuthTokens {
            plugin_id: request.payload,
            idempotency_key: request.idempotency_key,
        })
    }

    fn proxy_plugin_http_request(
        &self,
        request: vibex_core::PluginProxyHttpRequest,
    ) -> BackendFuture<'_, vibex_core::PluginProxyHttpResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::ProxyHttpRequest { request })
    }

    fn plugin_kv_get(
        &self,
        request: vibex_core::PluginKvGetRequest,
    ) -> BackendFuture<'_, serde_json::Value> {
        self.plugin_rpc(vibex_core::RemotePluginAction::KvGet { request })
    }

    fn plugin_kv_set(
        &self,
        request: MutationRequest<vibex_core::PluginKvSetRequest>,
    ) -> BackendFuture<'_, ()> {
        self.plugin_rpc(vibex_core::RemotePluginAction::KvSet {
            request: request.payload,
        })
    }

    fn plugin_kv_delete(
        &self,
        request: MutationRequest<vibex_core::PluginKvDeleteRequest>,
    ) -> BackendFuture<'_, bool> {
        self.plugin_rpc(vibex_core::RemotePluginAction::KvDelete {
            request: request.payload,
        })
    }

    fn plugin_kv_list(
        &self,
        request: vibex_core::PluginKvListRequest,
    ) -> BackendFuture<'_, vibex_core::PluginKvListResponse> {
        self.plugin_rpc(vibex_core::RemotePluginAction::KvList { request })
    }

    fn touch_plugin_last_used(&self, plugin_id: vibex_core::PluginId) -> BackendFuture<'_, bool> {
        self.plugin_rpc(vibex_core::RemotePluginAction::TouchLastUsed { plugin_id })
    }

    fn call_plugin_own_mcp_tool(
        &self,
        request: vibex_core::PluginCallOwnMcpToolRequest,
    ) -> BackendFuture<'_, serde_json::Value> {
        self.plugin_rpc(vibex_core::RemotePluginAction::CallOwnMcpTool { request })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use vibex_core::{EventId, RemoteEventV2, RemotePing, unix_timestamp_ms};

    #[derive(Clone)]
    struct MockTransport {
        events: Arc<Mutex<VecDeque<RemoteTransportEvent>>>,
        responses: Arc<Mutex<VecDeque<vibex_core::RemoteRpcResponseV2>>>,
        requests: Arc<Mutex<Vec<vibex_core::RemoteRpcRequestV2>>>,
        server_info: Arc<Mutex<Option<vibex_core::RemoteServerInfoV2>>>,
        lifecycle_signals: Arc<Mutex<Vec<RemoteLifecycleSignal>>>,
    }

    impl MockTransport {
        fn new(events: impl IntoIterator<Item = RemoteTransportEvent>) -> Self {
            Self {
                events: Arc::new(Mutex::new(events.into_iter().collect())),
                responses: Arc::new(Mutex::new(VecDeque::new())),
                requests: Arc::new(Mutex::new(Vec::new())),
                server_info: Arc::new(Mutex::new(None)),
                lifecycle_signals: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn with_responses(
            responses: impl IntoIterator<Item = vibex_core::RemoteRpcResponseV2>,
        ) -> Self {
            Self {
                events: Arc::new(Mutex::new(VecDeque::new())),
                responses: Arc::new(Mutex::new(responses.into_iter().collect())),
                requests: Arc::new(Mutex::new(Vec::new())),
                server_info: Arc::new(Mutex::new(None)),
                lifecycle_signals: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn requests(&self) -> Vec<vibex_core::RemoteRpcRequestV2> {
            self.requests.lock().expect("mock request lock").clone()
        }

        fn set_server_info(&self, server_info: vibex_core::RemoteServerInfoV2) {
            *self.server_info.lock().expect("mock server info lock") = Some(server_info);
        }

        fn lifecycle_signals(&self) -> Vec<RemoteLifecycleSignal> {
            self.lifecycle_signals
                .lock()
                .expect("mock lifecycle signal lock")
                .clone()
        }

        fn unavailable<T>() -> BackendFuture<'static, T> {
            Box::pin(async {
                Err(BackendError::unsupported(
                    "mock_unavailable",
                    "mock operation is unavailable",
                ))
            })
        }
    }

    impl RemoteTransport for MockTransport {
        fn state(&self) -> crate::transport::RemoteConnectionSnapshot {
            crate::transport::RemoteConnectionSnapshot {
                state: RemoteConnectionState::Online,
                ..Default::default()
            }
        }

        fn server_info(&self) -> Option<vibex_core::RemoteServerInfoV2> {
            self.server_info
                .lock()
                .expect("mock server info lock")
                .clone()
        }

        fn gateway_info(&self) -> Option<crate::transport::RemoteGatewayInfo> {
            None
        }

        fn connect(&self) -> BackendFuture<'_, vibex_core::RemoteServerInfoV2> {
            Self::unavailable()
        }

        fn disconnect(&self) -> BackendFuture<'_, ()> {
            Self::unavailable()
        }

        fn request(
            &self,
            request: vibex_core::RemoteRpcRequestV2,
        ) -> BackendFuture<'_, vibex_core::RemoteRpcResponseV2> {
            self.requests
                .lock()
                .expect("mock request lock")
                .push(request);
            let response = self
                .responses
                .lock()
                .expect("mock response lock")
                .pop_front();
            Box::pin(async move {
                response.ok_or_else(|| {
                    BackendError::unsupported("mock_unavailable", "mock operation is unavailable")
                })
            })
        }

        fn subscribe(
            &self,
            _request: vibex_core::RemoteSubscribeRequestV2,
        ) -> BackendFuture<'_, vibex_core::RemoteSubscriptionAcceptedV2> {
            Self::unavailable()
        }

        fn attach(
            &self,
            _request: vibex_core::RemoteAttachRequestV2,
        ) -> BackendFuture<'_, vibex_core::RemoteAttachmentAcceptedV2> {
            Self::unavailable()
        }

        fn detach(&self, _attachment_id: String) -> BackendFuture<'_, ()> {
            Self::unavailable()
        }

        fn send_binary(&self, _frame: vibex_core::RemoteBinaryFrame) -> BackendFuture<'_, ()> {
            Self::unavailable()
        }

        fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
            let events = self.events.clone();
            Box::pin(async move {
                Ok(events
                    .lock()
                    .map_err(|_| {
                        BackendError::failed("mock_poisoned", "mock event queue is unavailable")
                    })?
                    .pop_front())
            })
        }

        fn heartbeat(&self) -> BackendFuture<'_, ()> {
            Self::unavailable()
        }

        fn apply_lifecycle_signal(&self, signal: RemoteLifecycleSignal) {
            self.lifecycle_signals
                .lock()
                .expect("mock lifecycle signal lock")
                .push(signal);
        }

        fn cursors(&self) -> Vec<vibex_core::RemoteStreamCursor> {
            Vec::new()
        }
    }

    fn inbound(decision: SyncDecision) -> RemoteTransportEvent {
        RemoteTransportEvent::Event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "file".to_string(),
                generation: 1,
                sequence: 1,
                correlation_id: None,
                payload: None,
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision,
        })
    }

    fn full_control_server_info(enabled_features: &[&str]) -> vibex_core::RemoteServerInfoV2 {
        vibex_core::RemoteServerInfoV2 {
            server_kind: vibex_core::RemoteServerKind::Desktop,
            server_display_name: "dev".to_string(),
            device_display_name: "Vibex Mobile".to_string(),
            server_id: "server_test".to_string(),
            server_identity_public_key: "public".to_string(),
            desktop_version: "test".to_string(),
            protocol_range: vibex_core::RemoteProtocolVersionRange::v2(),
            selected_protocol: vibex_core::RemoteProtocolVersion { major: 2, minor: 0 },
            server_ephemeral_public_key: "ephemeral".to_string(),
            session_key_confirmation: "confirmation".to_string(),
            capabilities: Vec::new(),
            enabled_features: enabled_features
                .iter()
                .map(|feature| (*feature).to_string())
                .collect(),
            device_permissions: vibex_core::remote_permissions_for_level(
                vibex_core::RemoteDevicePermissionLevel::FullControl,
            ),
            session_epoch: 1,
            connection_id: vibex_core::RequestId::new(),
            server_time_ms: 0,
        }
    }

    #[test]
    fn event_subscription_skips_unrelated_controls_and_duplicate_events() {
        let transport: Arc<dyn RemoteTransport> = Arc::new(MockTransport::new([
            RemoteTransportEvent::Control(vibex_core::RemoteControlMessageV2::Pong(RemotePing {
                nonce: 1,
                sent_at_ms: 0,
            })),
            inbound(SyncDecision::IgnoreDuplicate),
            RemoteTransportEvent::Closed,
        ]));
        let mut subscription = RemoteEventSubscription {
            transport,
            session_catalog: None,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            runtime.block_on(subscription.next()).unwrap(),
            Some(BackendEvent::Disconnected)
        );
    }

    #[test]
    fn event_subscription_surfaces_server_close_as_disconnected() {
        let transport: Arc<dyn RemoteTransport> = Arc::new(MockTransport::new([
            RemoteTransportEvent::Control(vibex_core::RemoteControlMessageV2::Close(
                vibex_core::RemoteCloseReason {
                    code: vibex_core::RemoteCloseCode::Normal,
                    message: "idle timeout".to_string(),
                    retry: vibex_core::RemoteRetryClass::Reconnect,
                },
            )),
            inbound(SyncDecision::Apply),
        ]));
        let mut subscription = RemoteEventSubscription {
            transport,
            session_catalog: None,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            runtime.block_on(subscription.next()).unwrap(),
            Some(BackendEvent::Disconnected)
        );
    }

    #[test]
    fn event_subscription_keeps_running_after_non_domain_frames() {
        let transport: Arc<dyn RemoteTransport> = Arc::new(MockTransport::new([
            RemoteTransportEvent::Control(vibex_core::RemoteControlMessageV2::Pong(RemotePing {
                nonce: 2,
                sent_at_ms: 0,
            })),
            inbound(SyncDecision::Apply),
        ]));
        let mut subscription = RemoteEventSubscription {
            transport,
            session_catalog: None,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert!(matches!(
            runtime.block_on(subscription.next()).unwrap(),
            Some(BackendEvent::ProjectionInvalidated(
                vibex_backend::BackendProjection::Files
            ))
        ));
    }

    #[test]
    fn agent_notification_event_maps_to_the_typed_backend_event() {
        let notification = AgentNotificationIntent {
            notification_id: "turn-completed.session.event".to_string(),
            source_event_id: vibex_core::TimelineItemId::new(),
            session_id: vibex_core::VibexSessionId::new(),
            kind: vibex_core::AgentNotificationKind::TurnCompleted,
            created_at_ms: 1,
            expires_at_ms: 2,
            opaque_locator: "opaque-session".to_string(),
        };
        let mapped = map_remote_event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "agent_notification".to_string(),
                generation: 1,
                sequence: 1,
                correlation_id: None,
                payload: Some(serde_json::to_value(&notification).unwrap()),
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision: SyncDecision::Apply,
        });

        assert_eq!(mapped, BackendEvent::Notification(notification));
    }

    #[test]
    fn provider_channel_maps_plugin_changed_payload_and_preserves_plain_invalidation() {
        let catalog = vibex_core::RemotePluginChangedEvent::CatalogChanged;
        let mapped_catalog = map_remote_event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "provider".to_string(),
                generation: 1,
                sequence: 1,
                correlation_id: None,
                payload: Some(serde_json::to_value(&catalog).unwrap()),
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision: SyncDecision::Apply,
        });
        assert_eq!(mapped_catalog, BackendEvent::PluginsChanged(catalog));

        let settings = vibex_core::RemotePluginChangedEvent::SettingsChanged {
            plugin_id: vibex_core::PluginId::parse("acme.panel").unwrap(),
        };
        let mapped_settings = map_remote_event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "provider".to_string(),
                generation: 1,
                sequence: 2,
                correlation_id: None,
                payload: Some(serde_json::to_value(&settings).unwrap()),
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision: SyncDecision::Apply,
        });
        assert_eq!(mapped_settings, BackendEvent::PluginsChanged(settings));

        // Payload-less provider invalidation still routes to Management projection.
        let mapped_plain = map_remote_event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "provider".to_string(),
                generation: 1,
                sequence: 3,
                correlation_id: None,
                payload: None,
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision: SyncDecision::Apply,
        });
        assert_eq!(
            mapped_plain,
            BackendEvent::ProjectionInvalidated(vibex_backend::BackendProjection::Management)
        );
    }

    /// The desktop's Relay writer collapses a backlog of live timeline events
    /// into one marker per session. Whether the marker lands contiguously or
    /// after the gap it left, it is a timeline lag that names its session.
    #[test]
    fn relay_behind_marker_is_a_timeline_lag_naming_its_session() {
        let session_id = vibex_core::VibexSessionId::new();
        let marker = RemoteEventV2 {
            event_id: EventId::new(),
            channel: "agent_session".to_string(),
            generation: 1,
            sequence: 9,
            correlation_id: None,
            payload: Some(
                vibex_core::RemoteRelayBehindV1 {
                    session_id: Some(session_id.clone()),
                    after_sequence: Some(41),
                    skipped_events: 5,
                }
                .to_payload(),
            ),
            emitted_at_ms: unix_timestamp_ms(),
        };
        let expected = BackendEvent::Lagged {
            stream: BackendEventStream::Timeline,
            skipped: 5,
            refetch: BackendRefetch {
                session_id: Some(session_id),
                timeline: true,
                runtime: false,
                runtime_selection: false,
                projection: None,
            },
            observed_live: true,
        };
        let applied = map_remote_event(RemoteInboundEvent {
            event: marker.clone(),
            decision: SyncDecision::Apply,
        });
        assert_eq!(applied, expected);
        let after_gap =
            name_relay_behind_session(lagged_for_domain("agent_session", 0, true), &marker);
        assert_eq!(after_gap, expected);
        // An ordinary gap names nothing.
        let ordinary = RemoteEventV2 {
            payload: None,
            ..marker
        };
        let BackendEvent::Lagged { refetch, .. } =
            name_relay_behind_session(lagged_for_domain("agent_session", 0, true), &ordinary)
        else {
            panic!("a gap is a lag");
        };
        assert_eq!(refetch.session_id, None);
    }

    #[test]
    fn sidebar_event_maps_to_the_sidebar_projection() {
        let mapped = map_remote_event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "sidebar".to_string(),
                generation: 1,
                sequence: 1,
                correlation_id: None,
                payload: None,
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision: SyncDecision::Apply,
        });

        assert_eq!(
            mapped,
            BackendEvent::ProjectionInvalidated(vibex_backend::BackendProjection::Sidebar)
        );
    }

    #[test]
    fn projection_gap_is_live_but_control_resync_is_recovery_only() {
        let transport: Arc<dyn RemoteTransport> = Arc::new(MockTransport::new([
            inbound(SyncDecision::CatchUp {
                domain: "file".to_string(),
                generation: 1,
                after_cursor: 0,
            }),
            RemoteTransportEvent::Control(vibex_core::RemoteControlMessageV2::ResyncRequired(
                vibex_core::RemoteResyncRequired {
                    domain: "file".to_string(),
                    generation: 1,
                    reason: "reconnect".to_string(),
                    authoritative_operation: "file".to_string(),
                },
            )),
        ]));
        let mut subscription = RemoteEventSubscription {
            transport,
            session_catalog: None,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            runtime.block_on(subscription.next()).unwrap(),
            Some(BackendEvent::ProjectionInvalidated(
                vibex_backend::BackendProjection::Files
            ))
        );
        assert!(matches!(
            runtime.block_on(subscription.next()).unwrap(),
            Some(BackendEvent::Lagged {
                observed_live: false,
                refetch: BackendRefetch {
                    projection: Some(vibex_backend::BackendProjection::Files),
                    ..
                },
                ..
            })
        ));
    }

    #[test]
    fn remote_v1_capabilities_hide_dangerous_file_mutations() {
        let snapshot = remote_capabilities(None);
        assert!(snapshot.file.supports(BackendOperation::FileRead));
        assert!(snapshot.file.supports(BackendOperation::FileWrite));
        assert!(!snapshot.file.supports(BackendOperation::FileMove));
        assert!(!snapshot.file.supports(BackendOperation::FileDelete));
        assert!(!snapshot.git.supports(BackendOperation::GitWorktreeRead));
        assert!(!snapshot.git.supports(BackendOperation::GitWorktreeCreate));
        assert!(
            !snapshot
                .git
                .supports(BackendOperation::GitWorktreeLifecycleMutate)
        );
    }

    fn rpc_ok(payload: serde_json::Value) -> vibex_core::RemoteRpcResponseV2 {
        vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: Some(payload),
            error: None,
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        }
    }

    fn test_auth() -> RemoteAuthProof {
        RemoteAuthProof {
            device_id: vibex_core::DeviceId::new(),
            auth_token: "test-token".to_string(),
        }
    }

    fn sidebar_event(payload: Option<serde_json::Value>) -> RemoteTransportEvent {
        RemoteTransportEvent::Event(RemoteInboundEvent {
            event: RemoteEventV2 {
                event_id: EventId::new(),
                channel: "sidebar".to_string(),
                generation: 1,
                sequence: 1,
                correlation_id: None,
                payload,
                emitted_at_ms: unix_timestamp_ms(),
            },
            decision: SyncDecision::Apply,
        })
    }

    /// A runtime that predates catalogue revisions would reject the new request
    /// at deserialisation, so the client keeps reading the whole list there.
    #[tokio::test]
    async fn an_older_runtime_is_never_sent_a_catalogue_delta_read() {
        let transport = Arc::new(MockTransport::with_responses([rpc_ok(
            serde_json::json!({ "sessions": [] }),
        )]));
        transport.set_server_info(full_control_server_info(&["agent"]));
        let backend = WebRemoteBackend::new(transport.clone(), test_auth());
        assert!(!backend.supports_catalog_delta());
        let sync = backend.sync_session_catalog(false).await.unwrap();
        assert!(sync.full && sync.sidebar_changed && sync.workspaces_changed);
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].payload.as_ref().unwrap()["type"],
            "list_sessions"
        );
    }

    #[tokio::test]
    async fn a_runtime_with_catalogue_revisions_is_read_by_delta() {
        let transport = Arc::new(MockTransport::with_responses([
            rpc_ok(serde_json::json!({
                "catalogEpoch": 5, "revision": 3, "full": true,
                "upserted": [], "removed": [], "sidebarChanged": true, "workspacesChanged": true,
            })),
            rpc_ok(serde_json::json!({
                "catalogEpoch": 5, "revision": 4, "full": false,
                "upserted": [], "removed": [], "sidebarChanged": false, "workspacesChanged": false,
            })),
        ]));
        let mut info = full_control_server_info(&["agent"]);
        info.capabilities = vec![vibex_core::REMOTE_CAPABILITY_CATALOG_DELTA_V1.to_string()];
        transport.set_server_info(info);
        let backend = WebRemoteBackend::new(transport.clone(), test_auth());

        let first = backend.sync_session_catalog(false).await.unwrap();
        assert!(first.full);
        backend.commit_session_catalog(first.commit_token.unwrap());
        let second = backend.sync_session_catalog(false).await.unwrap();
        assert!(!second.full && !second.sessions_changed);
        assert!(!second.sidebar_changed && !second.workspaces_changed);

        let requests = transport.requests();
        assert_eq!(requests.len(), 2);
        let first = requests[0].payload.as_ref().unwrap();
        assert_eq!(first["type"], "list_sessions_since");
        assert!(first["data"].get("sinceRevision").is_none());
        let second = requests[1].payload.as_ref().unwrap();
        assert_eq!(second["data"]["catalogEpoch"], 5);
        assert_eq!(second["data"]["sinceRevision"], 3);
        assert!(requests[1].is_priority());
    }

    /// An older runtime that does not advertise `project_port.v1` never sees
    /// the RPCs: the client hides the feature instead of probing it.
    #[tokio::test]
    async fn project_port_is_offered_only_by_a_runtime_that_advertises_it() {
        let transport = Arc::new(MockTransport::with_responses([
            rpc_ok(serde_json::json!({
                "transfer": {
                    "transferId": "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21",
                    "state": "packing",
                    "expiresAtMs": 1,
                },
            })),
            rpc_ok(serde_json::json!({
                "chunk": {
                    "transferId": "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21",
                    "partId": "manifest", "chunkIndex": 0, "chunkCount": 1,
                    "sha256": "00", "dataBase64": "",
                },
            })),
        ]));
        transport.set_server_info(full_control_server_info(&["agent"]));
        let backend = WebRemoteBackend::new(transport.clone(), test_auth());
        assert!(!backend.supports_project_port());

        let mut info = full_control_server_info(&["agent"]);
        info.capabilities =
            vec![vibex_core::project_port::REMOTE_CAPABILITY_PROJECT_PORT_V1.to_string()];
        transport.set_server_info(info);
        assert!(backend.supports_project_port());

        let started = backend
            .project_port_export_start(MutationRequest::new(
                vibex_core::project_port::ProjectPortExportStartRequest {
                    project_id: vibex_core::ProjectId::new(),
                    selection: Default::default(),
                },
            ))
            .await
            .unwrap();
        assert_eq!(
            started.state,
            vibex_core::project_port::ProjectPortExportState::Packing
        );
        backend
            .project_port_download_chunk(vibex_core::project_port::ProjectPortChunkRequest {
                transfer_id: started.transfer_id,
                part_id: "manifest".to_string(),
                chunk_index: 0,
            })
            .await
            .unwrap();
        let requests = transport.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].payload.as_ref().unwrap()["type"],
            "project_port_export_start"
        );
        // Starting is a mutation with an idempotency key; a chunk is a read.
        assert!(requests[0].mutation.is_some());
        assert_eq!(
            requests[1].payload.as_ref().unwrap()["type"],
            "project_port_download_chunk"
        );
        assert!(requests[1].mutation.is_none());
    }

    /// A `sidebar` event naming a revision this connection already holds would
    /// only make the client read an empty delta, so it is not passed on. One
    /// without a payload, from an older runtime, still is.
    #[tokio::test]
    async fn a_sidebar_event_at_a_held_revision_is_not_passed_on() {
        let held = serde_json::json!({ "catalogEpoch": 5, "revision": 3 });
        let ahead = serde_json::json!({ "catalogEpoch": 5, "revision": 4 });
        let transport = Arc::new(MockTransport::new([
            sidebar_event(Some(held)),
            sidebar_event(Some(ahead)),
            sidebar_event(None),
        ]));
        transport
            .responses
            .lock()
            .unwrap()
            .push_back(rpc_ok(serde_json::json!({
                "catalogEpoch": 5, "revision": 3, "full": true,
                "upserted": [], "removed": [], "sidebarChanged": true, "workspacesChanged": true,
            })));
        let mut info = full_control_server_info(&["agent"]);
        info.capabilities = vec![vibex_core::REMOTE_CAPABILITY_CATALOG_DELTA_V1.to_string()];
        transport.set_server_info(info);
        let backend = WebRemoteBackend::new(transport.clone(), test_auth());
        let sync = backend.sync_session_catalog(false).await.unwrap();
        backend.commit_session_catalog(sync.commit_token.unwrap());

        let mut events = backend.subscribe_session_catalog_consumer().unwrap();
        let sidebar =
            BackendEvent::ProjectionInvalidated(vibex_backend::BackendProjection::Sidebar);
        assert_eq!(events.next().await.unwrap(), Some(sidebar.clone()));
        assert!(
            transport.events.lock().unwrap().len() == 1,
            "the held event was skipped"
        );
        assert_eq!(events.next().await.unwrap(), Some(sidebar));
    }

    /// A subscriber that does not consume the catalogue mirror (the desktop's
    /// pooled sidebar pump for a runtime it is not driving, say) must see every
    /// `sidebar` event, whatever revision the mirror holds; and an apply its
    /// caller never committed holds nothing back from the consumer either.
    #[tokio::test]
    async fn only_the_catalogue_consumer_skips_held_sidebar_events() {
        let held = serde_json::json!({ "catalogEpoch": 5, "revision": 3 });
        let transport = Arc::new(MockTransport::new([
            sidebar_event(Some(held.clone())),
            sidebar_event(Some(held.clone())),
            sidebar_event(Some(held)),
        ]));
        transport
            .responses
            .lock()
            .unwrap()
            .push_back(rpc_ok(serde_json::json!({
                "catalogEpoch": 5, "revision": 3, "full": true,
                "upserted": [], "removed": [], "sidebarChanged": true, "workspacesChanged": true,
            })));
        let mut info = full_control_server_info(&["agent"]);
        info.capabilities = vec![vibex_core::REMOTE_CAPABILITY_CATALOG_DELTA_V1.to_string()];
        transport.set_server_info(info);
        let backend = WebRemoteBackend::new(transport.clone(), test_auth());
        let sync = backend.sync_session_catalog(false).await.unwrap();
        let sidebar =
            BackendEvent::ProjectionInvalidated(vibex_backend::BackendProjection::Sidebar);

        // Not committed yet: even the consumer sees the event.
        let mut consumer = backend.subscribe_session_catalog_consumer().unwrap();
        assert_eq!(consumer.next().await.unwrap(), Some(sidebar.clone()));
        backend.commit_session_catalog(sync.commit_token.unwrap());

        // Committed: the plain subscriber still sees it; the consumer does not.
        let mut pooled = backend.subscribe().unwrap();
        assert_eq!(pooled.next().await.unwrap(), Some(sidebar.clone()));
        assert_eq!(transport.events.lock().unwrap().len(), 1);
        let mut consumer = backend.subscribe_session_catalog_consumer().unwrap();
        // The held event is skipped and the drained mock reads as a closed
        // stream.
        assert_eq!(
            consumer.next().await.unwrap(),
            Some(BackendEvent::Disconnected),
            "the held event was dropped"
        );
    }

    #[tokio::test]
    async fn archived_sessions_use_the_authoritative_bounded_read_operation() {
        let transport = Arc::new(MockTransport::with_responses((0..3).map(|_| {
            vibex_core::RemoteRpcResponseV2 {
                request_id: vibex_core::RequestId::new(),
                correlation_id: None,
                payload: Some(serde_json::json!({ "sessions": [] })),
                error: None,
                metadata: Default::default(),
                completed_at_ms: unix_timestamp_ms(),
            }
        })));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );
        for limit in [0, 12, usize::MAX] {
            assert!(
                backend
                    .list_archived_sessions(limit)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        let requests = transport.requests();
        assert_eq!(requests.len(), 3);
        for (request, expected_limit) in requests.iter().zip([0, 12, 500]) {
            assert_eq!(request.operation, "agent_session");
            assert!(request.mutation.is_none());
            let payload = request.payload.as_ref().unwrap();
            assert_eq!(payload["type"], "list_archived_sessions");
            assert_eq!(payload["data"]["limit"], expected_limit);
        }
    }

    #[test]
    fn remote_team_capabilities_require_server_support_and_mutation_permission() {
        let without = remote_capabilities(Some(&full_control_server_info(&["agent"])));
        assert!(!without.agent.supports(BackendOperation::AgentTeamRead));
        for level in [
            vibex_core::RemoteDevicePermissionLevel::ReadOnly,
            vibex_core::RemoteDevicePermissionLevel::ApproveOnly,
            vibex_core::RemoteDevicePermissionLevel::FullControl,
        ] {
            let mut info = full_control_server_info(&["agent", "agent_team"]);
            info.device_permissions = vibex_core::remote_permissions_for_level(level);
            let capabilities = remote_capabilities(Some(&info));
            assert!(capabilities.agent.supports(BackendOperation::AgentTeamRead));
            for operation in [
                BackendOperation::AgentTeamMutate,
                BackendOperation::AgentSessionAccess,
                BackendOperation::AgentSendMessageWithMentions,
                BackendOperation::AgentTeamPresentation,
            ] {
                assert_eq!(
                    capabilities.agent.supports(operation),
                    level == vibex_core::RemoteDevicePermissionLevel::FullControl
                );
            }
        }
    }

    fn team_send_request() -> vibex_core::HumanAgentMessageRequest {
        vibex_core::HumanAgentMessageRequest {
            message: SendAgentMessageRequest {
                session_id: VibexSessionId::new(),
                message_idempotency_key: "team-message".to_string(),
                desired_runtime: vibex_core::SessionRuntimeSelection::provider(
                    vibex_core::AgentId::parse("codex").unwrap(),
                    vibex_core::ProviderProfileId::parse("provider_test").unwrap(),
                    "test-model",
                ),
                text: "Read selected context".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: Default::default(),
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            },
            mentions: Vec::new(),
            side_chat_parent_session_id: None,
            plugin_authoring_id: None,
        }
    }

    #[tokio::test]
    async fn team_send_falls_back_for_plain_messages_but_never_discards_selected_references() {
        let transport = Arc::new(MockTransport::new([]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test".into(),
            },
        );
        let request =
            MutationRequest::new(team_send_request()).with_idempotency_key("message-envelope");
        let request_id = request.request_id.clone();
        assert_eq!(
            backend
                .send_message_with_mentions(request)
                .await
                .unwrap_err()
                .code,
            "mock_unavailable"
        );
        let sent = transport.requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].request_id, request_id);
        assert_eq!(sent[0].payload.as_ref().unwrap()["type"], "send_message");
        assert_eq!(
            sent[0].mutation.as_ref().unwrap().idempotency_key,
            "message-envelope"
        );

        let mut selected = team_send_request();
        selected.mentions.push(vibex_core::VibexUseMention::session(
            &VibexSessionId::new(),
            None,
        ));
        assert_eq!(
            backend
                .send_message_with_mentions(MutationRequest::new(selected.clone()))
                .await
                .unwrap_err()
                .code,
            "agent_team_unavailable"
        );
        assert_eq!(transport.requests().len(), 1);

        transport.set_server_info(full_control_server_info(&["agent", "agent_team"]));
        assert_eq!(
            backend
                .send_message_with_mentions(MutationRequest::new(selected))
                .await
                .unwrap_err()
                .code,
            "mock_unavailable"
        );
        let sent = transport.requests();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[1].payload.as_ref().unwrap()["type"],
            "send_message_with_mentions"
        );
        assert!(backend.unknown_mutation_queries.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn remote_send_inlines_local_image_attachments_as_data_urls() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-remote-inline-image-test-{}",
            vibex_core::RequestId::new()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let png_path = dir.join("pasted.png");
        let code_path = dir.join("notes.rs");
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-png-bytes";
        std::fs::write(&png_path, png_bytes).unwrap();
        std::fs::write(&code_path, b"fn main() {}").unwrap();

        let transport = Arc::new(MockTransport::new([]));
        transport.set_server_info(full_control_server_info(&["agent", "agent_team"]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test".into(),
            },
        );

        let mut request = team_send_request();
        request.message.attachments = vec![
            vibex_core::MessageAttachment {
                label: "粘贴的图片.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some(format!("file://{}", png_path.display())),
                inline_text_offset: Some(0),
            },
            vibex_core::MessageAttachment {
                label: "notes.rs".to_string(),
                mime_type: Some("text/plain".to_string()),
                uri: Some(format!("file://{}", code_path.display())),
                inline_text_offset: Some(1),
            },
            vibex_core::MessageAttachment {
                label: "remote-only.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some("file:///nonexistent-remote-host/assets/remote-only.png".to_string()),
                inline_text_offset: Some(2),
            },
            vibex_core::MessageAttachment {
                label: "already-inline.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some("data:image/png;base64,AAAA".to_string()),
                inline_text_offset: Some(3),
            },
        ];

        assert_eq!(
            backend
                .send_message_with_mentions(MutationRequest::new(request))
                .await
                .unwrap_err()
                .code,
            "mock_unavailable"
        );
        let sent = transport.requests();
        assert_eq!(
            sent.len(),
            2,
            "local non-image file attachment attempts remote staging before sending the message"
        );
        let send_request = sent
            .last()
            .expect("send_message_with_mentions request should be dispatched");
        let attachments =
            send_request.payload.as_ref().unwrap()["data"]["request"]["message"]["attachments"]
                .as_array()
                .expect("send_message_with_mentions should carry attachments");
        assert_eq!(attachments.len(), 4);

        let expected_data_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png_bytes)
        );
        assert_eq!(
            attachments[0]["uri"].as_str(),
            Some(expected_data_uri.as_str())
        );
        assert_eq!(attachments[0]["label"].as_str(), Some("粘贴的图片.png"));
        assert_eq!(attachments[0]["inlineTextOffset"].as_u64(), Some(0));
        assert_eq!(
            attachments[1]["uri"].as_str(),
            Some(format!("file://{}", code_path.display()).as_str())
        );
        assert_eq!(
            attachments[2]["uri"].as_str(),
            Some("file:///nonexistent-remote-host/assets/remote-only.png")
        );
        assert_eq!(
            attachments[3]["uri"].as_str(),
            Some("data:image/png;base64,AAAA")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn older_remote_peer_steering_payload_invalid_degrades_gracefully() {
        let legacy_invalid_payload = || vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: None,
            error: Some(vibex_core::RemoteProtocolError::from_error(
                vibex_core::VibexError::validation(
                    "remote_agent_payload_invalid",
                    "remote Agent operation payload is invalid",
                ),
            )),
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };
        let transport = Arc::new(MockTransport::with_responses([
            legacy_invalid_payload(),
            legacy_invalid_payload(),
        ]));
        transport.set_server_info(full_control_server_info(&["agent"]));
        let backend = WebRemoteBackend::new(
            transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test".into(),
            },
        );
        let sid = VibexSessionId::new();
        let supported = backend
            .native_steering_supported(sid.clone())
            .await
            .expect("older peer payload_invalid should degrade to false");
        assert!(!supported);

        let steer_err = backend
            .steer_message(MutationRequest::new(vibex_core::SteerAgentMessageRequest {
                session_id: sid,
                text: "steer older peer".to_string(),
                attachments: Vec::new(),
                correlation_id: None,
                prompt_context: None,
                provenance: vibex_core::MessageProvenance::HumanInput,
            }))
            .await
            .expect_err("older peer should report agent_steering_unavailable");
        assert_eq!(steer_err.kind, vibex_backend::BackendErrorKind::Unsupported);
        assert_eq!(steer_err.code, "agent_steering_unavailable");
    }

    #[test]
    fn remote_agent_session_lifecycle_capabilities_follow_device_permissions() {
        let full = remote_capabilities(Some(&full_control_server_info(&["agent"])));
        assert!(full.agent.supports(BackendOperation::AgentCreateSession));
        assert!(full.agent.supports(BackendOperation::AgentManageSession));

        let mut read_only = full_control_server_info(&["agent"]);
        read_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ReadOnly,
        );
        let read_only = remote_capabilities(Some(&read_only));
        assert!(
            read_only
                .agent
                .supports(BackendOperation::AgentListSessions)
        );
        assert!(
            !read_only
                .agent
                .supports(BackendOperation::AgentCreateSession)
        );
        assert!(
            !read_only
                .agent
                .supports(BackendOperation::AgentManageSession)
        );
    }

    #[test]
    fn remote_workspace_delete_capability_follows_device_permissions() {
        let full = remote_capabilities(Some(&full_control_server_info(&["workspace_file"])));
        assert!(full.workspace.supports(BackendOperation::WorkspaceList));
        assert!(full.workspace.supports(BackendOperation::WorkspaceDelete));
        // Browsing is a read of the authority's own namespace, so it follows
        // `ReadProject` rather than the mutation permission.
        assert!(
            full.workspace
                .supports(BackendOperation::WorkspaceBrowseDirectories)
        );

        let mut read_only = full_control_server_info(&["workspace_file"]);
        read_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ReadOnly,
        );
        let read_only = remote_capabilities(Some(&read_only));
        assert!(
            read_only
                .workspace
                .supports(BackendOperation::WorkspaceList)
        );
        assert!(
            read_only
                .workspace
                .supports(BackendOperation::WorkspaceBrowseDirectories)
        );
        assert!(
            !read_only
                .workspace
                .supports(BackendOperation::WorkspaceDelete)
        );
    }

    #[test]
    fn negotiated_remote_exposes_worktree_read_but_never_lifecycle_mutation() {
        let info = full_control_server_info(&["git", "git_worktree_read"]);
        let snapshot = remote_capabilities(Some(&info));
        assert!(snapshot.git.supports(BackendOperation::GitWorktreeRead));
        assert!(!snapshot.git.supports(BackendOperation::GitWorktreeCreate));
        assert!(
            !snapshot
                .git
                .supports(BackendOperation::GitWorktreeLifecycleMutate)
        );
        assert!(!snapshot.git.supports(BackendOperation::GitStashRead));
        assert!(!snapshot.git.supports(BackendOperation::GitStashMutate));
    }

    #[test]
    fn negotiated_remote_gates_git_stash_by_feature_and_permissions() {
        let full = full_control_server_info(&["git", "git_stash"]);
        let full_snapshot = remote_capabilities(Some(&full));
        assert!(full_snapshot.git.supports(BackendOperation::GitStashRead));
        assert!(full_snapshot.git.supports(BackendOperation::GitStashMutate));

        let mut read_only = full_control_server_info(&["git", "git_stash"]);
        read_only.device_permissions = vec![RemoteActionClass::ReadProject];
        let ro_snapshot = remote_capabilities(Some(&read_only));
        assert!(ro_snapshot.git.supports(BackendOperation::GitStashRead));
        assert!(!ro_snapshot.git.supports(BackendOperation::GitStashMutate));
    }

    #[test]
    fn backend_forwards_mobile_lifecycle_to_the_transport_owner() {
        let transport = Arc::new(MockTransport::new([]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        backend.apply_lifecycle_signal(RemoteLifecycleSignal::AppBackgrounded);
        backend.apply_lifecycle_signal(RemoteLifecycleSignal::AppResumed);

        assert_eq!(
            transport.lifecycle_signals(),
            vec![
                RemoteLifecycleSignal::AppBackgrounded,
                RemoteLifecycleSignal::AppResumed,
            ]
        );
    }

    #[tokio::test]
    async fn remote_lifecycle_mutations_ride_the_shared_operation_contract() {
        let transport = Arc::new(MockTransport::with_responses([]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );
        // A failed RPC still proves the call reached the typed Git operation
        // instead of a client-side unsupported stub.
        let error = backend
            .git_worktree_set_readiness(MutationRequest::new(GitWorktreeReadinessRequest {
                workspace_id: WorkspaceId::new(),
                state: vibex_core::GitWorktreeReadinessState::Reviewing,
                expected_source_head: None,
                expected_dirty_fingerprint: None,
                checks: Vec::new(),
            }))
            .await
            .unwrap_err();
        assert_ne!(error.code, "remote_worktree_mutation_unsupported");
    }

    #[tokio::test]
    async fn branch_checkout_rides_the_typed_git_operation() {
        let transport = Arc::new(MockTransport::with_responses([]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );
        let error = backend
            .git_branch_checkout(MutationRequest::new(GitBranchCheckoutRequest {
                workspace_id: WorkspaceId::new(),
                name: "feature/test".to_owned(),
            }))
            .await
            .unwrap_err();
        assert_eq!(error.code, "mock_unavailable");
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].operation, "git");
    }

    #[tokio::test]
    async fn sidebar_queue_mutations_ride_the_agent_operation() {
        let transport = Arc::new(MockTransport::with_responses([]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );
        let error = backend
            .mutate_sidebar_organization(
                vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused {
                    session_id: "session".to_owned(),
                    paused: true,
                },
                Some(7),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "mock_unavailable");
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_ne!(requests[0].operation, "unsupported");
    }

    #[tokio::test]
    async fn create_terminal_session_rides_the_agent_session_rpc() {
        let now = unix_timestamp_ms();
        let expected = AgentSession {
            id: VibexSessionId::new(),
            title: "Remote terminal".to_string(),
            project_id: ProjectId::new(),
            workspace_id: WorkspaceId::new(),
            workspace_root: "/published/workspace".to_string(),
            workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Terminal,
            terminal: Some(Box::new(vibex_core::TerminalSessionFacts {
                terminal_id: Some(TerminalId::new()),
                ..Default::default()
            })),
        };
        let transport = Arc::new(MockTransport::with_responses(vec![
            vibex_core::RemoteRpcResponseV2 {
                request_id: vibex_core::RequestId::new(),
                correlation_id: None,
                payload: Some(
                    serde_json::to_value(RemoteAgentCreateTerminalSessionResponse {
                        session: expected.clone(),
                    })
                    .unwrap(),
                ),
                error: None,
                metadata: Default::default(),
                completed_at_ms: now,
            },
        ]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        let created = backend
            .create_terminal_session(
                MutationRequest::new(vibex_core::CreateTerminalSessionRequest {
                    session_id: None,
                    agent_id: AgentId::parse("codex").unwrap(),
                    workspace_root: "/published/workspace".to_string(),
                    workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                    title: Some("Remote terminal".to_string()),
                    safety: None,
                    args: vec!["--model".to_string(), "gpt-5".to_string()],
                    first_prompt: Some("Check status".to_string()),
                    provider_profile_id: None,
                    tools: Default::default(),
                    rows: 24,
                    cols: 100,
                })
                .with_idempotency_key("remote-terminal-create-1"),
            )
            .await
            .unwrap();
        assert_eq!(created, expected);

        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].operation, "agent_session");
        assert_eq!(
            requests[0]
                .mutation
                .as_ref()
                .map(|mutation| mutation.idempotency_key.as_str()),
            Some("remote-terminal-create-1")
        );
        assert_eq!(
            requests[0].timeout_class,
            vibex_core::RemoteTimeoutClass::LongRunning
        );
        let payload = requests[0].payload.as_ref().unwrap();
        assert_eq!(payload["type"], "create_terminal_session");
        assert_eq!(payload["data"]["request"]["agentId"], "codex");
        assert_eq!(
            payload["data"]["request"]["workspaceRoot"],
            "/published/workspace"
        );
        assert_eq!(payload["data"]["request"]["firstPrompt"], "Check status");
    }

    #[tokio::test]
    async fn remote_provider_projection_keeps_entities_and_secret_mutation_private() {
        let transport = Arc::new(MockTransport::new([]));
        let backend = WebRemoteBackend::new(
            transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        // Entity reads and writes are real RPCs against the authoritative
        // runtime; the wire contract is covered end-to-end by the vibex-remote
        // router tests. What this client must guarantee locally is that the
        // secret mutation is still an explicit, audited mutation and that the
        // credential value is never mirrored into derived debug output.
        let secret = "remote-secret-must-stay-local";
        let secret_mutation =
            vibex_core::RemoteProviderCredentialSecretMutationRequest::from_request(
                RemoteAuthProof {
                    device_id: vibex_core::DeviceId::new(),
                    auth_token: "test-token".to_string(),
                },
                vibex_core::ProviderCredentialSecretMutationRequest {
                    model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
                    credential_id: vibex_core::RequestId::new(),
                    touched: true,
                    clear: false,
                    value: Some(secret.to_string()),
                },
            );
        assert!(
            vibex_core::RemoteProviderRequest::MutateProviderCredentialSecret(
                secret_mutation.clone(),
            )
            .is_mutation()
        );
        assert!(!format!("{secret_mutation:?}").contains(secret));

        let error = backend
            .mutate_provider_credential_secret(MutationRequest::new(
                vibex_core::ProviderCredentialSecretMutationRequest {
                    model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
                    credential_id: vibex_core::RequestId::new(),
                    touched: true,
                    clear: false,
                    value: Some(secret.to_string()),
                },
            ))
            .await
            .unwrap_err();
        assert_eq!(error.code, "mock_unavailable");
        assert!(!format!("{error:?}").contains(secret));
    }

    #[tokio::test]
    async fn remote_agent_config_summaries_use_the_redacted_provider_projection() {
        let expected = vibex_core::RemoteAgentConfigSummary {
            id: vibex_core::AgentId::parse("codex").unwrap(),
            label: "Codex".to_string(),
            enabled: true,
            installed: true,
            configured: true,
            config_status: vibex_core::AgentConfigStatus::Configured,
            runtime_status: vibex_core::AgentRuntimeStatus::Ready,
            model_count: 2,
            updated_at_ms: Some(11),
        };
        let transport = Arc::new(MockTransport::with_responses([
            vibex_core::RemoteRpcResponseV2 {
                request_id: vibex_core::RequestId::new(),
                correlation_id: None,
                payload: Some(
                    serde_json::to_value(vibex_core::RemoteAgentConfigSummaryListResponse {
                        agents: vec![expected.clone()],
                    })
                    .unwrap(),
                ),
                error: None,
                metadata: Default::default(),
                completed_at_ms: unix_timestamp_ms(),
            },
        ]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        assert_eq!(
            backend.list_agent_config_summaries(true).await.unwrap(),
            vec![expected]
        );
        let requests = transport.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].operation, "provider_settings");
        assert_eq!(
            requests[0].payload.as_ref().unwrap()["type"],
            "list_agent_summaries"
        );
        assert_eq!(
            requests[0].payload.as_ref().unwrap()["data"]["includeDisabled"],
            true
        );
    }

    #[test]
    fn remote_management_exposes_redacted_profiles_health_and_runtime_probes() {
        let snapshot = remote_capabilities(None);
        assert!(
            snapshot
                .management
                .supports(BackendOperation::ManagementProfiles)
        );
        assert!(
            snapshot
                .management
                .supports(BackendOperation::ManagementHealth)
        );
        assert!(
            snapshot
                .management
                .supports(BackendOperation::ManagementRuntimeProbeRead)
        );
        assert!(
            snapshot
                .management
                .supports(BackendOperation::ManagementRuntimeProbeMutate)
        );
        assert!(
            !snapshot
                .management
                .supports(BackendOperation::ManagementProfileSelect)
        );
        assert!(matches!(
            snapshot.device.availability,
            vibex_backend::CapabilityAvailability::Unsupported
        ));
    }

    #[test]
    fn remote_runtime_probe_capabilities_follow_provider_permissions() {
        let mut info = full_control_server_info(&["provider_settings"]);
        info.device_permissions = vec![RemoteActionClass::ReadProviderSettings];

        let snapshot = remote_capabilities(Some(&info));

        assert!(
            snapshot
                .management
                .supports(BackendOperation::ManagementRuntimeProbeRead)
        );
        assert!(
            !snapshot
                .management
                .supports(BackendOperation::ManagementRuntimeProbeMutate)
        );
    }

    #[test]
    fn negotiated_action_permissions_distinguish_provider_reads_from_mutations() {
        let transport = Arc::new(MockTransport::new([]));
        let mut info = full_control_server_info(&["provider_settings"]);
        info.device_permissions = vec![RemoteActionClass::ReadProviderSettings];
        transport.set_server_info(info.clone());
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        assert!(backend.permits_remote_action(RemoteActionClass::ReadProviderSettings));
        assert!(!backend.permits_remote_action(RemoteActionClass::MutateProviderSettings));

        info.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::FullControl,
        );
        transport.set_server_info(info);
        assert!(backend.permits_remote_action(RemoteActionClass::MutateProviderSettings));
    }

    #[test]
    fn shared_facade_tracks_capability_additions_and_removals_after_reconnect() {
        let transport = Arc::new(MockTransport::new([]));
        let backend = Arc::new(WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        ));
        let facade = backend.facade();

        assert!(
            !facade
                .capabilities()
                .device
                .supports(BackendOperation::DevicePairing)
        );

        transport.set_server_info(full_control_server_info(&[
            "device_management",
            "device_pairing",
        ]));
        assert!(
            backend
                .capability_snapshot()
                .device
                .supports(BackendOperation::DevicePairing)
        );
        assert!(
            facade
                .capabilities()
                .device
                .supports(BackendOperation::DevicePairing)
        );

        transport.set_server_info(full_control_server_info(&["device_management"]));
        assert!(
            !backend
                .capability_snapshot()
                .device
                .supports(BackendOperation::DevicePairing)
        );
        assert!(
            !facade
                .capabilities()
                .device
                .supports(BackendOperation::DevicePairing)
        );
    }

    #[test]
    fn full_control_v2_device_management_is_advertised_only_when_negotiated() {
        let info = full_control_server_info(&["device_management", "device_pairing"]);
        let snapshot = remote_capabilities(Some(&info));
        assert!(snapshot.device.supports(BackendOperation::DevicePairing));
        assert!(snapshot.device.supports(BackendOperation::DeviceList));
        assert!(snapshot.device.supports(BackendOperation::DeviceRevoke));

        let mut without_pairing_route = info;
        without_pairing_route
            .enabled_features
            .retain(|feature| feature != "device_pairing");
        let snapshot = remote_capabilities(Some(&without_pairing_route));
        assert!(!snapshot.device.supports(BackendOperation::DevicePairing));
        assert!(snapshot.device.supports(BackendOperation::DeviceList));
    }

    #[test]
    fn the_pairing_publication_read_survives_a_runtime_with_no_published_route() {
        // The whole point of the read: a runtime that advertises no pairing
        // route is the one whose publication list has to be readable, or the
        // page cannot say why pairing is unavailable.
        let info = full_control_server_info(&["device_management", "device_pairing_publications"]);
        let snapshot = remote_capabilities(Some(&info));
        assert!(
            snapshot
                .device
                .supports(BackendOperation::DevicePairingPublications)
        );
        assert!(!snapshot.device.supports(BackendOperation::DevicePairing));

        // A peer that predates the read does not get the page that needs it.
        let without = full_control_server_info(&["device_management"]);
        let snapshot = remote_capabilities(Some(&without));
        assert!(
            !snapshot
                .device
                .supports(BackendOperation::DevicePairingPublications)
        );

        // The read follows the same action class as `DeviceList`: a grant that
        // may not read device management hides both, and it is the *read*
        // class rather than the pairing verb's own feature that decides.
        let mut no_device_read =
            full_control_server_info(&["device_management", "device_pairing_publications"]);
        no_device_read.device_permissions = vec![vibex_core::RemoteActionClass::ReadAgentSession];
        let snapshot = remote_capabilities(Some(&no_device_read));
        assert!(
            !snapshot
                .device
                .supports(BackendOperation::DevicePairingPublications)
        );
        assert!(!snapshot.device.supports(BackendOperation::DeviceList));
    }

    #[test]
    fn agent_account_auth_is_advertised_only_when_negotiated_and_permitted() {
        let info = full_control_server_info(&["agent", "agent_account_auth"]);
        let snapshot = remote_capabilities(Some(&info));
        assert!(snapshot.agent.supports(BackendOperation::AgentAuthRead));
        assert!(snapshot.agent.supports(BackendOperation::AgentAuthManage));

        let without_feature = full_control_server_info(&["agent"]);
        let snapshot = remote_capabilities(Some(&without_feature));
        assert!(!snapshot.agent.supports(BackendOperation::AgentAuthRead));
        assert!(!snapshot.agent.supports(BackendOperation::AgentAuthManage));

        let mut approve_only = info.clone();
        approve_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ApproveOnly,
        );
        let snapshot = remote_capabilities(Some(&approve_only));
        assert!(snapshot.agent.supports(BackendOperation::AgentAuthRead));
        assert!(!snapshot.agent.supports(BackendOperation::AgentAuthManage));

        let mut read_only = info;
        read_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ReadOnly,
        );
        let snapshot = remote_capabilities(Some(&read_only));
        assert!(snapshot.agent.supports(BackendOperation::AgentAuthRead));
        assert!(!snapshot.agent.supports(BackendOperation::AgentAuthManage));
    }

    #[test]
    fn elicitation_responses_follow_the_advertised_permission_list() {
        let mut approve_only = full_control_server_info(&["agent"]);
        approve_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ApproveOnly,
        );
        let snapshot = remote_capabilities(Some(&approve_only));
        assert!(
            snapshot
                .agent
                .supports(BackendOperation::AgentResolveApproval)
        );
        assert!(
            snapshot
                .agent
                .supports(BackendOperation::AgentRespondElicitation),
            "an approving device must see the elicitation form the server accepts"
        );

        let mut read_only = full_control_server_info(&["agent"]);
        read_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ReadOnly,
        );
        let snapshot = remote_capabilities(Some(&read_only));
        assert!(
            !snapshot
                .agent
                .supports(BackendOperation::AgentRespondElicitation)
        );
    }

    #[test]
    fn worktree_lifecycle_is_advertised_only_when_the_authority_serves_it() {
        let without = remote_capabilities(Some(&full_control_server_info(&[
            "git",
            "git_worktree_read",
        ])));
        assert!(!without.git.supports(BackendOperation::GitWorktreeCreate));
        assert!(
            !without
                .git
                .supports(BackendOperation::GitWorktreeLifecycleMutate)
        );

        let with = remote_capabilities(Some(&full_control_server_info(&[
            "git",
            "git_worktree_read",
            "git_worktree_lifecycle",
        ])));
        assert!(with.git.supports(BackendOperation::GitWorktreeRead));
        assert!(with.git.supports(BackendOperation::GitWorktreeCreate));
        assert!(
            with.git
                .supports(BackendOperation::GitWorktreeLifecycleMutate)
        );
    }

    #[test]
    fn restricted_devices_report_permission_required_operations() {
        let mut read_only = full_control_server_info(&["agent", "device_management"]);
        read_only.device_permissions = vibex_core::remote_permissions_for_level(
            vibex_core::RemoteDevicePermissionLevel::ReadOnly,
        );
        let snapshot = remote_capabilities(Some(&read_only));
        assert!(snapshot.agent.supports(BackendOperation::AgentListSessions));
        assert!(
            snapshot
                .agent
                .requires_permission(BackendOperation::AgentSendMessage)
        );
        assert!(
            !snapshot
                .agent
                .requires_permission(BackendOperation::AgentListSessions)
        );
        assert_eq!(
            snapshot.device.availability,
            vibex_backend::CapabilityAvailability::RequiresPermission,
            "a read-only device is denied every device-management operation"
        );
        assert!(
            snapshot
                .device
                .requires_permission(BackendOperation::DeviceList)
        );

        let full = remote_capabilities(Some(&full_control_server_info(&["agent"])));
        assert!(full.agent.permission_required.is_empty());
        assert!(full.device.permission_required.is_empty());
    }

    #[test]
    fn timeline_display_settings_are_advertised_only_when_negotiated() {
        let without_feature = full_control_server_info(&["agent"]);
        let snapshot = remote_capabilities(Some(&without_feature));
        assert!(
            !snapshot
                .agent
                .supports(BackendOperation::AgentGetTimelineDisplaySettings)
        );

        let with_feature = full_control_server_info(&["agent", "agent_timeline_display_settings"]);
        let snapshot = remote_capabilities(Some(&with_feature));
        assert!(
            snapshot
                .agent
                .supports(BackendOperation::AgentGetTimelineDisplaySettings)
        );

        let disconnected = remote_capabilities(None);
        assert!(
            !disconnected
                .agent
                .supports(BackendOperation::AgentGetTimelineDisplaySettings)
        );
    }

    #[test]
    fn composer_draft_is_advertised_only_when_negotiated() {
        let without_feature = full_control_server_info(&["agent"]);
        let snapshot = remote_capabilities(Some(&without_feature));
        assert!(
            !snapshot
                .agent
                .supports(BackendOperation::AgentGetComposerDraft)
        );

        let with_feature = full_control_server_info(&["agent", "agent_composer_draft"]);
        let snapshot = remote_capabilities(Some(&with_feature));
        assert!(
            snapshot
                .agent
                .supports(BackendOperation::AgentGetComposerDraft)
        );

        let disconnected = remote_capabilities(None);
        assert!(
            !disconnected
                .agent
                .supports(BackendOperation::AgentGetComposerDraft)
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn disconnect_waits_for_active_disconnect_guards_before_closing_transport() {
        let transport = Arc::new(MockTransport::new([]));
        let backend = WebRemoteBackend::new(
            transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        // No guard held: disconnect reaches the transport immediately.
        let immediate = backend.disconnect().await;
        assert!(
            immediate.is_err(),
            "mock transport disconnect returns mock_unavailable immediately"
        );

        // With two guards held: disconnect must wait until BOTH drop.
        let guard_one = backend.acquire_disconnect_guard();
        let guard_two = backend.acquire_disconnect_guard();
        let backend_for_disconnect = backend.clone();
        let mut disconnect_task =
            tokio::spawn(async move { backend_for_disconnect.disconnect().await });

        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut disconnect_task)
                .await
                .is_err(),
            "disconnect must remain pending while any submission guard is held"
        );

        drop(guard_one);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut disconnect_task)
                .await
                .is_err(),
            "disconnect must remain pending until the last submission guard drops"
        );

        drop(guard_two);
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(1), disconnect_task)
            .await
            .expect("disconnect should resume immediately after the last guard drops")
            .expect("disconnect task should not panic");
        assert!(
            outcome.is_err(),
            "disconnect should invoke transport.disconnect once drained"
        );
    }

    #[tokio::test]
    async fn subscription_quota_rpcs_forward_agent_and_force_refresh_flags() {
        let quota = AgentSubscriptionQuota {
            agent_id: AgentId::parse("antigravity").unwrap(),
            agent_label: "Google Antigravity".to_string(),
            status: vibex_core::AgentQuotaStatus::Available,
            source: "agy-cli".to_string(),
            account_label: Some("remote@example.com".to_string()),
            plan_label: Some("Consumer".to_string()),
            auth_mode: Some("Google OAuth".to_string()),
            windows: Vec::new(),
            balances: Vec::new(),
            details: Vec::new(),
            note: None,
            fetched_at_ms: 1_700_000_000_000,
        };
        let list = AgentSubscriptionQuotaList {
            items: vec![quota.clone()],
            fetched_at_ms: 1_700_000_000_000,
        };
        let responses = vec![
            vibex_core::RemoteRpcResponseV2 {
                request_id: vibex_core::RequestId::new(),
                correlation_id: None,
                payload: Some(
                    serde_json::to_value(vibex_core::RemoteAgentSubscriptionQuotaResponse {
                        quota: quota.clone(),
                    })
                    .unwrap(),
                ),
                error: None,
                metadata: Default::default(),
                completed_at_ms: unix_timestamp_ms(),
            },
            vibex_core::RemoteRpcResponseV2 {
                request_id: vibex_core::RequestId::new(),
                correlation_id: None,
                payload: Some(
                    serde_json::to_value(vibex_core::RemoteAgentSubscriptionQuotaListResponse {
                        list: list.clone(),
                    })
                    .unwrap(),
                ),
                error: None,
                metadata: Default::default(),
                completed_at_ms: unix_timestamp_ms(),
            },
        ];
        let transport = Arc::new(MockTransport::with_responses(responses));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        let fetched = backend
            .agent_subscription_quota(AgentId::parse("antigravity").unwrap(), true)
            .await
            .unwrap();
        assert_eq!(fetched, quota);

        let fetched_list = backend.list_agent_subscription_quotas(false).await.unwrap();
        assert_eq!(fetched_list, list);

        let requests = transport.requests();
        assert_eq!(requests.len(), 2);

        assert_eq!(requests[0].operation, "agent_session");
        assert!(requests[0].mutation.is_none());
        assert_eq!(
            requests[0].timeout_class,
            vibex_core::RemoteTimeoutClass::Standard
        );
        let single_payload = requests[0].payload.as_ref().unwrap();
        assert_eq!(single_payload["type"], "get_subscription_quota");
        assert_eq!(single_payload["data"]["agentId"], "antigravity");
        assert_eq!(single_payload["data"]["forceRefresh"], true);

        assert_eq!(requests[1].operation, "agent_session");
        assert!(requests[1].mutation.is_none());
        assert_eq!(
            requests[1].timeout_class,
            vibex_core::RemoteTimeoutClass::LongRunning
        );
        let list_payload = requests[1].payload.as_ref().unwrap();
        assert_eq!(list_payload["type"], "list_subscription_quotas");
        assert_eq!(list_payload["data"]["forceRefresh"], false);
    }

    #[test]
    fn is_unknown_mutation_error_includes_socket_write_timeout() {
        for code in [
            "remote_rpc_timeout",
            "remote_rpc_result_unknown",
            "remote_socket_write_failed",
            "remote_socket_write_timeout",
        ] {
            assert!(
                super::is_unknown_mutation_error(&BackendError::offline(code, "uncertain")),
                "{code} must be classified as an unknown mutation outcome"
            );
        }
        assert!(!super::is_unknown_mutation_error(&BackendError::offline(
            "remote_socket_down",
            "socket was closed before write"
        )));
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn rpc_burst_from_backends_sharing_a_transport_stays_below_gateway_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct ConcurrencyTrackingTransport {
            in_flight: Arc<AtomicUsize>,
            max_in_flight: Arc<AtomicUsize>,
            total_requests: Arc<AtomicUsize>,
            server_limit: usize,
            gate: Arc<RemoteRpcGate>,
        }

        impl RemoteTransport for ConcurrencyTrackingTransport {
            fn rpc_gate(&self) -> Option<Arc<RemoteRpcGate>> {
                Some(self.gate.clone())
            }

            fn state(&self) -> crate::transport::RemoteConnectionSnapshot {
                crate::transport::RemoteConnectionSnapshot {
                    state: RemoteConnectionState::Online,
                    ..Default::default()
                }
            }

            fn server_info(&self) -> Option<vibex_core::RemoteServerInfoV2> {
                None
            }

            fn gateway_info(&self) -> Option<crate::transport::RemoteGatewayInfo> {
                None
            }

            fn connect(&self) -> BackendFuture<'_, vibex_core::RemoteServerInfoV2> {
                MockTransport::unavailable()
            }

            fn disconnect(&self) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn request(
                &self,
                request: vibex_core::RemoteRpcRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteRpcResponseV2> {
                let in_flight = self.in_flight.clone();
                let max_in_flight = self.max_in_flight.clone();
                let total_requests = self.total_requests.clone();
                let server_limit = self.server_limit;
                Box::pin(async move {
                    let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight.fetch_max(current, Ordering::SeqCst);
                    total_requests.fetch_add(1, Ordering::SeqCst);
                    if current > server_limit {
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        return Err(BackendError::conflict(
                            "remote_rpc_concurrency_limit",
                            "remote RPC concurrency limit was reached",
                        ));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(15)).await;
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    Ok(vibex_core::RemoteRpcResponseV2 {
                        request_id: request.request_id,
                        correlation_id: None,
                        payload: Some(
                            serde_json::to_value(vibex_core::RemoteProviderProfileListResponse {
                                profiles: Vec::new(),
                            })
                            .unwrap(),
                        ),
                        error: None,
                        metadata: Default::default(),
                        completed_at_ms: unix_timestamp_ms(),
                    })
                })
            }

            fn subscribe(
                &self,
                _request: vibex_core::RemoteSubscribeRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteSubscriptionAcceptedV2> {
                MockTransport::unavailable()
            }

            fn attach(
                &self,
                _request: vibex_core::RemoteAttachRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteAttachmentAcceptedV2> {
                MockTransport::unavailable()
            }

            fn detach(&self, _attachment_id: String) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn send_binary(&self, _frame: vibex_core::RemoteBinaryFrame) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn heartbeat(&self) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn apply_lifecycle_signal(&self, _signal: RemoteLifecycleSignal) {}

            fn cursors(&self) -> Vec<vibex_core::RemoteStreamCursor> {
                Vec::new()
            }
        }

        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let total_requests = Arc::new(AtomicUsize::new(0));
        let transport = Arc::new(ConcurrencyTrackingTransport {
            in_flight: in_flight.clone(),
            max_in_flight: max_in_flight.clone(),
            total_requests: total_requests.clone(),
            server_limit: 32,
            gate: Arc::new(RemoteRpcGate::default()),
        });
        let auth = RemoteAuthProof {
            device_id: vibex_core::DeviceId::new(),
            auth_token: "test-token".to_string(),
        };
        // Two independent backends over one connection, as a desktop window
        // and its sidebar would build them: one gate, not two.
        let backends = [
            WebRemoteBackend::new(transport.clone(), auth.clone()),
            WebRemoteBackend::new(transport, auth),
        ];
        assert!(Arc::ptr_eq(&backends[0].rpc_gate, &backends[1].rpc_gate));

        let mut handles = Vec::new();
        for index in 0..48 {
            let cloned = backends[index % 2].clone();
            handles.push(tokio::spawn(async move { cloned.list_profiles().await }));
        }
        for handle in handles {
            let profiles = handle
                .await
                .expect("task should join")
                .expect("paced burst RPC should succeed without hitting gateway limit");
            assert!(profiles.is_empty());
        }
        assert_eq!(total_requests.load(Ordering::SeqCst), 48);
        assert!(
            max_in_flight.load(Ordering::SeqCst) <= super::DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS,
            "the shared gate should cap in-flight RPCs at {} (observed {})",
            super::DEFAULT_CLIENT_MAX_IN_FLIGHT_RPCS,
            max_in_flight.load(Ordering::SeqCst)
        );
    }

    #[cfg(not(target_family = "wasm"))]
    // Paused clock: the jittered backoff runs to its cap without waiting.
    #[tokio::test(start_paused = true)]
    async fn rpc_retries_transient_remote_rpc_concurrency_limit_and_succeeds() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct TransientLimitTransport {
            failures_remaining: Arc<AtomicUsize>,
            attempts: Arc<AtomicUsize>,
        }

        impl RemoteTransport for TransientLimitTransport {
            fn state(&self) -> crate::transport::RemoteConnectionSnapshot {
                crate::transport::RemoteConnectionSnapshot {
                    state: RemoteConnectionState::Online,
                    ..Default::default()
                }
            }

            fn server_info(&self) -> Option<vibex_core::RemoteServerInfoV2> {
                None
            }

            fn gateway_info(&self) -> Option<crate::transport::RemoteGatewayInfo> {
                None
            }

            fn connect(&self) -> BackendFuture<'_, vibex_core::RemoteServerInfoV2> {
                MockTransport::unavailable()
            }

            fn disconnect(&self) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn request(
                &self,
                request: vibex_core::RemoteRpcRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteRpcResponseV2> {
                let failures_remaining = self.failures_remaining.clone();
                let attempts = self.attempts.clone();
                Box::pin(async move {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    if failures_remaining
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |rem| rem.checked_sub(1))
                        .is_ok()
                    {
                        return Err(BackendError::conflict(
                            "remote_rpc_concurrency_limit",
                            "remote RPC concurrency limit was reached",
                        ));
                    }
                    Ok(vibex_core::RemoteRpcResponseV2 {
                        request_id: request.request_id,
                        correlation_id: None,
                        payload: Some(
                            serde_json::to_value(vibex_core::RemoteProviderProfileListResponse {
                                profiles: Vec::new(),
                            })
                            .unwrap(),
                        ),
                        error: None,
                        metadata: Default::default(),
                        completed_at_ms: unix_timestamp_ms(),
                    })
                })
            }

            fn subscribe(
                &self,
                _request: vibex_core::RemoteSubscribeRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteSubscriptionAcceptedV2> {
                MockTransport::unavailable()
            }

            fn attach(
                &self,
                _request: vibex_core::RemoteAttachRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteAttachmentAcceptedV2> {
                MockTransport::unavailable()
            }

            fn detach(&self, _attachment_id: String) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn send_binary(&self, _frame: vibex_core::RemoteBinaryFrame) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn heartbeat(&self) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn apply_lifecycle_signal(&self, _signal: RemoteLifecycleSignal) {}

            fn cursors(&self) -> Vec<vibex_core::RemoteStreamCursor> {
                Vec::new()
            }
        }

        let attempts = Arc::new(AtomicUsize::new(0));
        let transport = Arc::new(TransientLimitTransport {
            failures_remaining: Arc::new(AtomicUsize::new(2)),
            attempts: attempts.clone(),
        });
        let backend = WebRemoteBackend::new(
            transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        let profiles = backend
            .list_profiles()
            .await
            .expect("transient concurrency limit should succeed after retry");
        assert!(profiles.is_empty());
        assert_eq!(attempts.load(Ordering::SeqCst), 3);

        // Exhausting all retry attempts still surfaces the original error.
        let exhausted_attempts = Arc::new(AtomicUsize::new(0));
        let exhausted_transport = Arc::new(TransientLimitTransport {
            failures_remaining: Arc::new(AtomicUsize::new(99)),
            attempts: exhausted_attempts.clone(),
        });
        let exhausted_backend = WebRemoteBackend::new(
            exhausted_transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );
        let err = exhausted_backend
            .list_profiles()
            .await
            .expect_err("persistent concurrency limit should surface error once retries exhaust");
        assert_eq!(err.code, "remote_rpc_concurrency_limit");
        assert_eq!(
            exhausted_attempts.load(Ordering::SeqCst),
            1 + super::REMOTE_RPC_CONCURRENCY_RETRY_ATTEMPTS as usize
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn concurrency_retry_delay_doubles_to_its_cap_with_bounded_jitter() {
        use std::time::Duration;
        assert_eq!(concurrency_retry_delay(0, 0), Duration::from_millis(125));
        assert_eq!(
            concurrency_retry_delay(0, u32::MAX / 2 + 1),
            Duration::from_millis(250)
        );
        assert!(concurrency_retry_delay(0, u32::MAX) < Duration::from_millis(375));
        assert_eq!(concurrency_retry_delay(2, 0), Duration::from_millis(500));
        assert_eq!(concurrency_retry_delay(10, 0), Duration::from_millis(4_000));
        assert!(concurrency_retry_delay(10, u32::MAX) < Duration::from_millis(12_000));
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn bot_and_forge_rpcs_decode_json_roundtripped_null_payloads() {
        use vibex_backend::{BotBackend as _, ForgeBackend as _};

        fn roundtrip_null_response() -> vibex_core::RemoteRpcResponseV2 {
            let wire = serde_json::to_string(&rpc_ok(serde_json::Value::Null)).unwrap();
            let decoded: vibex_core::RemoteRpcResponseV2 = serde_json::from_str(&wire).unwrap();
            assert_eq!(
                decoded.payload, None,
                "JSON null payload decodes into Option::None on RemoteRpcResponseV2"
            );
            decoded
        }

        let error_response = vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: None,
            error: Some(vibex_core::RemoteProtocolError::from_error(
                vibex_core::VibexError::validation("bot_room_delete_denied", "cannot delete room"),
            )),
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };

        let transport = Arc::new(MockTransport::with_responses([
            roundtrip_null_response(),
            roundtrip_null_response(),
            roundtrip_null_response(),
            roundtrip_null_response(),
            error_response,
        ]));
        let backend = WebRemoteBackend::new(
            transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        backend
            .delete_bot_room("room-1".to_string())
            .await
            .expect("delete_bot_room should succeed with a wire-null payload");

        let released = backend
            .release_managed_session(vibex_core::BotId::new(), vibex_core::VibexSessionId::new())
            .await
            .expect("release_managed_session should decode a wire-null payload as None");
        assert!(released.is_none());

        backend
            .set_file_viewed(
                "owner/repo".to_string(),
                1,
                "abc123".to_string(),
                "src/lib.rs".to_string(),
                true,
            )
            .await
            .expect("set_file_viewed should succeed with a wire-null payload");

        let decode_err = backend
            .list_bot_rooms()
            .await
            .expect_err("non-nullable bot_rpc return types must still fail on null payloads");
        assert_eq!(decode_err.code, "remote_payload_decode_failed");

        let protocol_err = backend
            .delete_bot_room("room-2".to_string())
            .await
            .expect_err("protocol errors must not be treated as a null success payload");
        assert_eq!(protocol_err.code, "bot_room_delete_denied");
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn dismiss_offer_falls_back_to_mark_inbox_state_on_older_remote_runtimes() {
        use vibex_backend::BotBackend as _;

        let bot_id = vibex_core::BotId::new();
        let dismissed_offer_id = "forge_default_branch_ci_fix:org/repo:run:50233263461".to_string();
        let remaining_offer_id = "forge_default_branch_ci_fix:org/repo:run:50430218180".to_string();
        let bot_record = vibex_core::BotRecord {
            id: bot_id.clone(),
            slug: "fangfang".to_string(),
            name: "方方".to_string(),
            description: String::new(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: vibex_core::BotAvatar::default(),
            reply_style: vibex_core::BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: vibex_core::BotAutonomyPreset::Cautious,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: vibex_core::SessionToolSettings::default(),
            execution_policy: vibex_core::BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: vibex_core::WorkspaceId::new(),
            home_session_id: Some(vibex_core::VibexSessionId::new()),
            accepted_offers: Vec::new(),
            memory_config: vibex_core::BotMemoryConfig::default(),
            look_around: vibex_core::BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
            archived_at_ms: None,
        };
        let make_offer = |offer_id: &str| vibex_core::BotOfferCard {
            offer_id: offer_id.to_string(),
            kind: "forge_default_branch_ci_fix".to_string(),
            title: format!("Investigate CI failure ({offer_id})"),
            description: "Staged Bug Detective offer card for owner confirmation.".to_string(),
            action_label: "Investigate & Open Fix PR".to_string(),
            payload: serde_json::json!({}),
            accepted: false,
            dismissed: false,
            created_at_ms: 1_700_000_000_000,
            session_id: None,
        };
        let status_with_both = vibex_core::BotStatusSnapshot {
            bot: bot_record.clone(),
            expression: vibex_core::BotExpressionState::Idle,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you: Vec::new(),
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 0,
            first_look: None,
            authority_host_label: "remote-host".to_string(),
            is_headless_server: true,
            quota_resume_at_ms: None,
            pending_offers: vec![
                make_offer(&dismissed_offer_id),
                make_offer(&remaining_offer_id),
            ],
        };
        let mark_reply = vibex_core::BotInboxMark {
            target_kind: "needs_you".to_string(),
            target_id: format!("offer:{dismissed_offer_id}"),
            state: vibex_core::BotInboxMarkState::Cleared,
            updated_at_ms: unix_timestamp_ms(),
        };

        let legacy_invalid_payload = vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: None,
            error: Some(vibex_core::RemoteProtocolError::from_error(
                vibex_core::VibexError::validation(
                    "remote_agent_payload_invalid",
                    "remote Agent operation payload is invalid",
                ),
            )),
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };
        let non_fallback_error = vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: None,
            error: Some(vibex_core::RemoteProtocolError::from_error(
                vibex_core::VibexError::validation("bot_not_found", "Bot was not found"),
            )),
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };

        let transport = Arc::new(MockTransport::with_responses([
            // 1. Older server rejects `DismissOffer` with `remote_agent_payload_invalid`.
            legacy_invalid_payload,
            // 2. Fallback clears `offer:<id>` via `MarkInboxState`.
            rpc_ok(serde_json::to_value(&mark_reply).unwrap()),
            // 3. Fallback returns the bot record via `GetBot`.
            rpc_ok(serde_json::to_value(&bot_record).unwrap()),
            // 4. Subsequent `get_bot_status` from a pre-filter server still includes both cards.
            rpc_ok(serde_json::to_value(&status_with_both).unwrap()),
            // 5. Subsequent `list_bot_statuses` from a pre-filter server still includes both cards.
            rpc_ok(serde_json::to_value(vec![status_with_both.clone()]).unwrap()),
            // 6. Unrelated errors must not fall back.
            non_fallback_error,
        ]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        let returned = backend
            .dismiss_offer(bot_id.clone(), dismissed_offer_id.clone())
            .await
            .expect("dismiss_offer should succeed via MarkInboxState fallback");
        assert_eq!(returned.id, bot_id);

        let status = backend
            .get_bot_status(bot_id.clone())
            .await
            .expect("get_bot_status should succeed");
        assert_eq!(status.pending_offers.len(), 1);
        assert_eq!(status.pending_offers[0].offer_id, remaining_offer_id);

        let statuses = backend
            .list_bot_statuses()
            .await
            .expect("list_bot_statuses should succeed");
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].pending_offers.len(), 1);
        assert_eq!(statuses[0].pending_offers[0].offer_id, remaining_offer_id);

        let err = backend
            .dismiss_offer(bot_id.clone(), remaining_offer_id.clone())
            .await
            .expect_err("non-payload errors must propagate without fallback");
        assert_eq!(err.code, "bot_not_found");

        // Verify the exact wire requests issued during the fallback sequence.
        let sent_requests = transport.requests();
        assert_eq!(sent_requests.len(), 6);
        let decode_bot_action =
            |req: &vibex_core::RemoteRpcRequestV2| -> vibex_core::RemoteBotAction {
                let parsed: RemoteAgentRequest =
                    serde_json::from_value(req.payload.clone().unwrap()).unwrap();
                match parsed {
                    RemoteAgentRequest::BotRpc(rpc) => rpc.request,
                    other => panic!("expected BotRpc, got {other:?}"),
                }
            };
        assert_eq!(
            decode_bot_action(&sent_requests[0]),
            vibex_core::RemoteBotAction::DismissOffer {
                bot_id: bot_id.clone(),
                offer_key: dismissed_offer_id.clone(),
            }
        );
        assert_eq!(
            decode_bot_action(&sent_requests[1]),
            vibex_core::RemoteBotAction::MarkInboxState {
                bot_id: bot_id.clone(),
                item_key: format!("offer:{dismissed_offer_id}"),
                state: vibex_core::BotInboxMarkState::Cleared,
            }
        );
        assert_eq!(
            decode_bot_action(&sent_requests[2]),
            vibex_core::RemoteBotAction::GetBot {
                bot_id: bot_id.clone(),
            }
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn list_bot_statuses_and_needs_you_fall_back_per_bot_on_legacy_row_mapping_error() {
        use vibex_backend::BotBackend as _;

        let make_bot = |slug: &str, name: &str, paused: bool| vibex_core::BotRecord {
            id: vibex_core::BotId::new(),
            slug: slug.to_string(),
            name: name.to_string(),
            description: String::new(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: vibex_core::BotAvatar::default(),
            reply_style: vibex_core::BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused,
            first_look_completed: true,
            default_runtime: None,
            autonomy_preset: vibex_core::BotAutonomyPreset::Cautious,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: vibex_core::SessionToolSettings::default(),
            execution_policy: vibex_core::BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: vibex_core::WorkspaceId::new(),
            home_session_id: Some(vibex_core::VibexSessionId::new()),
            accepted_offers: Vec::new(),
            memory_config: vibex_core::BotMemoryConfig::default(),
            look_around: vibex_core::BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
            archived_at_ms: None,
        };

        let bot_ok = make_bot("bot-ok", "Healthy Bot", false);
        let bot_skewed = make_bot("bot-skewed", "Cloud Mirror Bot", true);
        let needs_you_entry = vibex_core::BotNeedsYouEntry {
            id: "item:item_1".to_string(),
            bot_id: bot_ok.id.clone(),
            bot_name: bot_ok.name.clone(),
            item_id: None,
            item_number: Some(1),
            session_id: bot_ok.home_session_id.clone().unwrap(),
            worker_session_id: None,
            title: "Approve release".to_string(),
            detail: "Waiting for confirmation".to_string(),
            question_detail: None,
            linked_pr_url: None,
            options: Vec::new(),
            approval_request_id: None,
            source_instance_id: None,
            source_instance_label: None,
            peer_collaboration_id: None,
            peer_action_kind: None,
            peer_recipient_label: None,
            peer_reply_draft: None,
            peer_redaction_warning: None,
            cloud_action: None,
            unread: true,
            created_at_ms: 1_700_000_100_000,
        };
        let status_ok = vibex_core::BotStatusSnapshot {
            bot: bot_ok.clone(),
            expression: vibex_core::BotExpressionState::NeedsYou,
            active_workers: Vec::new(),
            managed_sessions: Vec::new(),
            needs_you: vec![needs_you_entry.clone()],
            pending_waits: Vec::new(),
            open_items: Vec::new(),
            unread_count: 1,
            first_look: None,
            authority_host_label: "dev".to_string(),
            is_headless_server: true,
            quota_resume_at_ms: None,
            pending_offers: Vec::new(),
        };

        let row_map_error = || vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: None,
            error: Some(vibex_core::RemoteProtocolError::from_error(
                vibex_core::VibexError::storage(
                    "bot_session_list_failed",
                    "failed to map bot_sessions row",
                ),
            )),
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };
        let offline_error = vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: None,
            error: Some(vibex_core::RemoteProtocolError::from_error(
                vibex_core::VibexError::new(
                    vibex_core::ErrorCategory::Remote,
                    "remote_offline",
                    "runtime offline",
                ),
            )),
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };

        let transport = Arc::new(MockTransport::with_responses([
            // 1. Bulk ListBotStatuses fails on legacy server due to bot_skewed's row.
            row_map_error(),
            // 2. Fallback ListBots returns both active bots.
            rpc_ok(serde_json::to_value(vec![bot_ok.clone(), bot_skewed.clone()]).unwrap()),
            // 3. Per-bot GetBotStatus for bot_ok succeeds.
            rpc_ok(serde_json::to_value(&status_ok).unwrap()),
            // 4. Per-bot GetBotStatus for bot_skewed still fails with row_map_error.
            row_map_error(),
            // 5. Offline error on ListBotStatuses must propagate directly without fallback.
            offline_error,
            // 6. Global ListNeedsYou fails on legacy server due to bot_skewed's row.
            row_map_error(),
            // 7. Fallback ListBots returns both active bots.
            rpc_ok(serde_json::to_value(vec![bot_ok.clone(), bot_skewed.clone()]).unwrap()),
            // 8. Per-bot ListNeedsYou for bot_ok succeeds.
            rpc_ok(serde_json::to_value(vec![needs_you_entry.clone()]).unwrap()),
            // 9. Per-bot ListNeedsYou for bot_skewed fails and is skipped.
            row_map_error(),
        ]));
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test-token".to_string(),
            },
        );

        let statuses = backend
            .list_bot_statuses()
            .await
            .expect("list_bot_statuses should recover via per-bot fallback");
        assert_eq!(statuses.len(), 2);
        assert_eq!(statuses[0].bot.id, bot_ok.id);
        assert_eq!(
            statuses[0].expression,
            vibex_core::BotExpressionState::NeedsYou
        );
        assert_eq!(statuses[0].needs_you.len(), 1);
        assert_eq!(statuses[1].bot.id, bot_skewed.id);
        assert_eq!(
            statuses[1].expression,
            vibex_core::BotExpressionState::Paused
        );
        assert_eq!(statuses[1].authority_host_label, "dev");
        assert!(statuses[1].is_headless_server);

        let err = backend
            .list_bot_statuses()
            .await
            .expect_err("offline error must not fall back");
        assert_eq!(err.code, "remote_offline");

        let needs_you = backend
            .list_needs_you(None)
            .await
            .expect("list_needs_you(None) should recover via per-bot fallback");
        assert_eq!(needs_you.len(), 1);
        assert_eq!(needs_you[0].id, needs_you_entry.id);
        assert_eq!(transport.requests().len(), 9);
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn inline_local_image_attachments_skips_dir_empty_oversize_and_inlines_regular_files() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-remote-inline-img-{}-{}",
            std::process::id(),
            vibex_core::RequestId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let png_bytes = b"\x89PNG\r\n\x1a\nvalid-image";
        let valid_path = dir.join("valid.png");
        std::fs::write(&valid_path, png_bytes).unwrap();

        let dir_path = dir.join("folder.png");
        std::fs::create_dir_all(&dir_path).unwrap();

        let empty_path = dir.join("empty.png");
        std::fs::write(&empty_path, b"").unwrap();

        let oversize_path = dir.join("oversize.png");
        let oversize_file = std::fs::File::create(&oversize_path).unwrap();
        oversize_file
            .set_len(MAX_REMOTE_INLINE_IMAGE_BYTES + 1)
            .unwrap();
        drop(oversize_file);

        let dir_uri = format!("file://{}", dir_path.display());
        let empty_uri = format!("file://{}", empty_path.display());
        let oversize_uri = format!("file://{}", oversize_path.display());

        let mut attachments = vec![
            vibex_core::MessageAttachment {
                label: "valid.png".to_string(),
                mime_type: None,
                uri: Some(format!("file://{}", valid_path.display())),
                inline_text_offset: None,
            },
            vibex_core::MessageAttachment {
                label: "folder.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some(dir_uri.clone()),
                inline_text_offset: None,
            },
            vibex_core::MessageAttachment {
                label: "empty.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some(empty_uri.clone()),
                inline_text_offset: None,
            },
            vibex_core::MessageAttachment {
                label: "oversize.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some(oversize_uri.clone()),
                inline_text_offset: None,
            },
        ];

        #[cfg(unix)]
        {
            let link_path = dir.join("link.png");
            std::os::unix::fs::symlink(&valid_path, &link_path).unwrap();
            attachments.push(vibex_core::MessageAttachment {
                label: "link.png".to_string(),
                mime_type: Some("image/png".to_string()),
                uri: Some(format!("file://{}", link_path.display())),
                inline_text_offset: None,
            });
        }

        inline_local_image_attachments(&mut attachments).await;

        let expected_data_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png_bytes)
        );
        assert_eq!(
            attachments[0].uri.as_deref(),
            Some(expected_data_uri.as_str())
        );
        assert_eq!(attachments[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(attachments[1].uri.as_deref(), Some(dir_uri.as_str()));
        assert_eq!(attachments[2].uri.as_deref(), Some(empty_uri.as_str()));
        assert_eq!(attachments[3].uri.as_deref(), Some(oversize_uri.as_str()));
        #[cfg(unix)]
        assert_eq!(
            attachments[4].uri.as_deref(),
            Some(expected_data_uri.as_str()),
            "symlink to regular image file should be inlined"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn remote_backend_recovers_poisoned_capabilities_and_disconnect_drain_mutexes() {
        let transport = Arc::new(MockTransport::new([]));
        transport.set_server_info(full_control_server_info(&["agent", "workspace"]));
        let backend = WebRemoteBackend::new(
            transport,
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "test".into(),
            },
        );

        // Poison capabilities mutex and verify update/read recover cleanly.
        let _ = std::thread::spawn({
            let capabilities = Arc::clone(&backend.capabilities);
            move || {
                let _guard = capabilities.lock().unwrap();
                panic!("intentional capabilities poison");
            }
        })
        .join();
        assert!(backend.capabilities.is_poisoned());
        let snapshot = backend.capability_snapshot();
        assert_eq!(
            snapshot.agent.availability,
            vibex_backend::CapabilityAvailability::Available
        );

        // Hold a disconnect guard, poison disconnect_drain, acquire a second guard,
        // start disconnect, verify it waits while guards are active, and verify dropping
        // both guards wakes disconnect promptly instead of stalling for 90s.
        let guard = backend.acquire_disconnect_guard();
        let _ = std::thread::spawn({
            let drain = Arc::clone(&backend.disconnect_drain);
            move || {
                let _lock = drain.lock().unwrap();
                panic!("intentional disconnect_drain poison");
            }
        })
        .join();
        assert!(backend.disconnect_drain.is_poisoned());
        let guard_after_poison = backend.acquire_disconnect_guard();

        let backend_for_disconnect = backend.clone();
        let mut disconnect_task =
            tokio::spawn(async move { backend_for_disconnect.disconnect().await });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), &mut disconnect_task)
                .await
                .is_err(),
            "disconnect must wait while guards remain active even after mutex poison"
        );
        drop(guard);
        drop(guard_after_poison);

        let result = tokio::time::timeout(std::time::Duration::from_secs(2), disconnect_task)
            .await
            .expect("disconnect must wake promptly after guard drop despite poisoned mutex")
            .expect("disconnect task should not panic");
        assert_eq!(
            result
                .expect_err("mock transport disconnect returns mock_unavailable")
                .code,
            "mock_unavailable"
        );
        assert_eq!(
            backend
                .disconnect_drain
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .active,
            0
        );
    }

    #[cfg(not(target_family = "wasm"))]
    #[tokio::test]
    async fn write_terminal_streams_binary_input_and_falls_back_to_rpc_on_error() {
        use std::sync::atomic::{AtomicBool, Ordering};

        #[derive(Clone)]
        struct BinaryTerminalMockTransport {
            epoch: u64,
            fail_binary: Arc<AtomicBool>,
            binary_frames: Arc<Mutex<Vec<vibex_core::RemoteBinaryFrame>>>,
            rpc_requests: Arc<Mutex<Vec<vibex_core::RemoteRpcRequestV2>>>,
        }

        impl RemoteTransport for BinaryTerminalMockTransport {
            fn state(&self) -> crate::transport::RemoteConnectionSnapshot {
                crate::transport::RemoteConnectionSnapshot {
                    state: RemoteConnectionState::Online,
                    session_epoch: Some(self.epoch),
                    ..Default::default()
                }
            }

            fn server_info(&self) -> Option<vibex_core::RemoteServerInfoV2> {
                Some(full_control_server_info(&["terminal"]))
            }

            fn gateway_info(&self) -> Option<crate::transport::RemoteGatewayInfo> {
                None
            }

            fn connect(&self) -> BackendFuture<'_, vibex_core::RemoteServerInfoV2> {
                MockTransport::unavailable()
            }

            fn disconnect(&self) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn request(
                &self,
                request: vibex_core::RemoteRpcRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteRpcResponseV2> {
                let req_id = request.request_id.clone();
                self.rpc_requests.lock().unwrap().push(request);
                Box::pin(async move {
                    Ok(vibex_core::RemoteRpcResponseV2 {
                        request_id: req_id,
                        correlation_id: None,
                        payload: Some(
                            serde_json::to_value(RemoteTerminalWriteResponse { written: true })
                                .unwrap(),
                        ),
                        error: None,
                        metadata: vibex_core::RemoteRpcResultMetadata::default(),
                        completed_at_ms: unix_timestamp_ms(),
                    })
                })
            }

            fn subscribe(
                &self,
                _request: vibex_core::RemoteSubscribeRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteSubscriptionAcceptedV2> {
                MockTransport::unavailable()
            }

            fn attach(
                &self,
                _request: vibex_core::RemoteAttachRequestV2,
            ) -> BackendFuture<'_, vibex_core::RemoteAttachmentAcceptedV2> {
                MockTransport::unavailable()
            }

            fn detach(&self, _attachment_id: String) -> BackendFuture<'_, ()> {
                MockTransport::unavailable()
            }

            fn send_binary(&self, frame: vibex_core::RemoteBinaryFrame) -> BackendFuture<'_, ()> {
                if self.fail_binary.load(Ordering::SeqCst) {
                    return Box::pin(async {
                        Err(BackendError::offline(
                            "binary_down",
                            "binary channel closed",
                        ))
                    });
                }
                self.binary_frames.lock().unwrap().push(frame);
                Box::pin(async { Ok(()) })
            }

            fn next_event(&self) -> BackendFuture<'_, Option<RemoteTransportEvent>> {
                Box::pin(async { Ok(None) })
            }

            fn heartbeat(&self) -> BackendFuture<'_, ()> {
                Box::pin(async { Ok(()) })
            }

            fn apply_lifecycle_signal(&self, _signal: RemoteLifecycleSignal) {}

            fn cursors(&self) -> Vec<vibex_core::RemoteStreamCursor> {
                Vec::new()
            }
        }

        let transport = Arc::new(BinaryTerminalMockTransport {
            epoch: 7,
            fail_binary: Arc::new(AtomicBool::new(false)),
            binary_frames: Arc::new(Mutex::new(Vec::new())),
            rpc_requests: Arc::new(Mutex::new(Vec::new())),
        });
        let backend = WebRemoteBackend::new(
            transport.clone(),
            RemoteAuthProof {
                device_id: vibex_core::DeviceId::new(),
                auth_token: "tok".into(),
            },
        );
        let tid = vibex_core::TerminalId::new();

        backend
            .write_terminal(MutationRequest::new(TerminalWriteRequest {
                terminal_id: tid.clone(),
                data: "ls ".to_string(),
            }))
            .await
            .expect("first binary write");
        backend
            .write_terminal(MutationRequest::new(TerminalWriteRequest {
                terminal_id: tid.clone(),
                data: "-la\n".to_string(),
            }))
            .await
            .expect("second binary write");

        {
            let frames = transport.binary_frames.lock().unwrap();
            assert_eq!(frames.len(), 2);
            assert_eq!(
                frames[0].header.kind,
                vibex_core::RemoteBinaryFrameKind::TerminalInput
            );
            assert_eq!(frames[0].header.stream_id, tid.as_str());
            assert_eq!(frames[0].header.generation, 7);
            assert_eq!(frames[0].header.sequence, 1);
            assert!(frames[0].header.request_id.is_none());
            assert_eq!(frames[0].payload, b"ls ");
            assert_eq!(frames[1].header.sequence, 2);
            assert_eq!(frames[1].payload, b"-la\n");
            assert!(transport.rpc_requests.lock().unwrap().is_empty());
        }

        // Simulate transient binary error: must fall back to JSON-RPC and roll
        // back the unused sequence so the next binary frame stays contiguous.
        transport.fail_binary.store(true, Ordering::SeqCst);
        backend
            .write_terminal(MutationRequest::new(TerminalWriteRequest {
                terminal_id: tid.clone(),
                data: "pwd\n".to_string(),
            }))
            .await
            .expect("rpc fallback write");
        assert_eq!(transport.rpc_requests.lock().unwrap().len(), 1);

        transport.fail_binary.store(false, Ordering::SeqCst);
        backend
            .write_terminal(MutationRequest::new(TerminalWriteRequest {
                terminal_id: tid.clone(),
                data: "id\n".to_string(),
            }))
            .await
            .expect("resumed binary write");
        let frames = transport.binary_frames.lock().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(
            frames[2].header.sequence, 3,
            "failed binary send must roll back its sequence so subsequent frames remain contiguous"
        );
        assert_eq!(frames[2].payload, b"id\n");
    }

    #[tokio::test]
    async fn search_mcp_market_expands_chinese_queries_against_legacy_remote_server() {
        let sample_entry = |id: &str, name: &str| vibex_core::McpMarketEntry {
            id: id.to_string(),
            name: name.to_string(),
            description: Some(format!("{name} description")),
            homepage: None,
            transport: vibex_core::McpServerTransportKind::Stdio,
            command: Some("npx".to_string()),
            args: Vec::new(),
            url: None,
            env: Vec::new(),
            version: None,
            author: None,
            repository: None,
            package_kind: Some("npm".to_string()),
            status: Some("active".to_string()),
            updated_at: None,
            icon_url: None,
        };
        let rpc_ok = |resp: vibex_core::McpMarketSearchResponse| vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: Some(
                serde_json::to_value(vibex_core::RemoteProviderMcpMarketSearchResponse {
                    result: resp,
                })
                .expect("serialize response"),
            ),
            error: None,
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };

        // 1. Legacy server silently ignores 2-char Chinese query `飞书`
        //    (returns default browse page with `search_notice: None`).
        // 2 & 3. Client detects legacy server and re-queries `feishu` & `lark`.
        let transport = Arc::new(MockTransport::with_responses(vec![
            rpc_ok(vibex_core::McpMarketSearchResponse {
                entries: vec![sample_entry("ac.anticheat/ocean", "Ocean Anti-Cheat")],
                has_more: true,
                next_cursor: None,
                total_matches: 100,
                total_is_exact: false,
                effective_queries: Vec::new(),
                search_notice: None,
            }),
            rpc_ok(vibex_core::McpMarketSearchResponse {
                entries: vec![sample_entry("io.github.a/feishu-mcp", "Feishu MCP")],
                has_more: false,
                next_cursor: None,
                total_matches: 1,
                total_is_exact: true,
                effective_queries: Vec::new(),
                search_notice: None,
            }),
            rpc_ok(vibex_core::McpMarketSearchResponse {
                entries: vec![
                    sample_entry("io.github.a/feishu-mcp", "Feishu MCP"),
                    sample_entry("io.github.b/lark-mcp", "Lark MCP"),
                ],
                has_more: false,
                next_cursor: None,
                total_matches: 2,
                total_is_exact: true,
                effective_queries: Vec::new(),
                search_notice: None,
            }),
        ]));

        let backend = WebRemoteBackend::new(transport.clone(), test_auth());
        let response = backend
            .search_mcp_market(vibex_core::McpMarketSearchRequest {
                query: Some("飞书".to_string()),
                limit: Some(20),
                offset: Some(0),
                cursor: None,
                transport: None,
            })
            .await
            .expect("legacy fallback should succeed");

        let ids: Vec<&str> = response.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["io.github.a/feishu-mcp", "io.github.b/lark-mcp"]);
        assert_eq!(response.effective_queries, vec!["feishu", "lark"]);
        assert_eq!(
            response.search_notice,
            Some(vibex_core::McpMarketSearchNotice::TranslatedKeywords)
        );
        assert_eq!(transport.requests.lock().unwrap().len(), 3);

        // Unmappable non-ASCII query returns explicit empty notice without RPC.
        let unmappable = backend
            .search_mcp_market(vibex_core::McpMarketSearchRequest {
                query: Some("天気".to_string()),
                limit: Some(20),
                offset: Some(0),
                cursor: None,
                transport: None,
            })
            .await
            .expect("unmappable non-ASCII should return empty notice");
        assert!(unmappable.entries.is_empty());
        assert_eq!(
            unmappable.search_notice,
            Some(vibex_core::McpMarketSearchNotice::NonAsciiUnsupported)
        );
        assert_eq!(transport.requests.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn search_mcp_market_trusts_modern_remote_server_in_one_rpc() {
        let rpc_ok = |resp: vibex_core::McpMarketSearchResponse| vibex_core::RemoteRpcResponseV2 {
            request_id: vibex_core::RequestId::new(),
            correlation_id: None,
            payload: Some(
                serde_json::to_value(vibex_core::RemoteProviderMcpMarketSearchResponse {
                    result: resp,
                })
                .expect("serialize response"),
            ),
            error: None,
            metadata: Default::default(),
            completed_at_ms: unix_timestamp_ms(),
        };
        let transport = Arc::new(MockTransport::with_responses(vec![rpc_ok(
            vibex_core::McpMarketSearchResponse {
                entries: Vec::new(),
                has_more: false,
                next_cursor: None,
                total_matches: 0,
                total_is_exact: true,
                effective_queries: vec!["feishu".to_string(), "lark".to_string()],
                search_notice: Some(vibex_core::McpMarketSearchNotice::TranslatedKeywords),
            },
        )]));

        let backend = WebRemoteBackend::new(transport.clone(), test_auth());
        let response = backend
            .search_mcp_market(vibex_core::McpMarketSearchRequest {
                query: Some("飞书".to_string()),
                limit: Some(20),
                offset: Some(0),
                cursor: None,
                transport: None,
            })
            .await
            .expect("modern server response should pass through");

        assert_eq!(response.effective_queries, vec!["feishu", "lark"]);
        assert_eq!(
            response.search_notice,
            Some(vibex_core::McpMarketSearchNotice::TranslatedKeywords)
        );
        assert_eq!(transport.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn office_backend_advertises_capabilities_and_attaches_idempotency_keys_on_mutations() {
        use vibex_backend::OfficeBackend as _;

        let info = full_control_server_info(&["office"]);
        let caps = remote_capabilities(Some(&info));
        assert!(caps.office.supports(BackendOperation::OfficeRead));
        assert!(caps.office.supports(BackendOperation::OfficeMutate));

        let session_id = vibex_core::OfficeSessionId::new();
        let outcome = vibex_core::OfficeEditOutcome {
            applied: true,
            doc_version: "v2".to_string(),
            recalculated_cells: 1,
            cycle_cells: 0,
            unevaluated_cells: 0,
            refusal: None,
        };

        let transport = Arc::new(MockTransport::with_responses(vec![
            vibex_core::RemoteRpcResponseV2 {
                request_id: vibex_core::RequestId::new(),
                correlation_id: None,
                payload: Some(serde_json::to_value(&outcome).unwrap()),
                error: None,
                metadata: Default::default(),
                completed_at_ms: unix_timestamp_ms(),
            },
        ]));
        let backend = WebRemoteBackend::new(transport.clone(), test_auth());

        let returned = backend
            .apply_office_edits(
                MutationRequest::new(vibex_core::ApplyOfficeEditsRequest {
                    session_id: session_id.clone(),
                    edit: vibex_core::OfficeEditRequest {
                        expect_version: "v1".to_string(),
                        operations: vec![vibex_core::OfficeEditOperation::XlsxSetCellInput {
                            sheet_index: 0,
                            cell_a1: "A1".to_string(),
                            input: "99".to_string(),
                        }],
                    },
                })
                .with_idempotency_key("office-edit-key-1")
                .with_expected_revision("fsrev_1"),
            )
            .await
            .expect("remote office mutation succeeds");
        assert_eq!(returned.doc_version, "v2");

        let sent = transport.requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].operation, "workspace_file");
        let contract = sent[0]
            .mutation
            .as_ref()
            .expect("office mutation must include RemoteMutationContract");
        assert_eq!(contract.idempotency_key, "office-edit-key-1");
        assert_eq!(contract.expected_revision.as_deref(), Some("fsrev_1"));
    }
}
