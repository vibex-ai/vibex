use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use vibex_agent::{
    AgentManager, MessageSubmissionCoordinator, RuntimeLifecycleService, RuntimeSelectionService,
};
use vibex_config_switch::ProviderConfigService;
use vibex_core::{
    AgentSessionState, DeviceId, ErrorCategory, EventId, FetchTimelineRequest, GitStashAction,
    McpAppBridgeRequest, McpAppBridgeResponse, OpenWorkspaceRequest, ProjectWorkspaceSummary,
    RemoteActionClass, RemoteAgentAttachRuntimeResponse, RemoteAgentCancelRuntimeSwitchResponse,
    RemoteAgentCatchUpRequest, RemoteAgentCatchUpResponse, RemoteAgentComposerDraftResponse,
    RemoteAgentContinueTurnResponse, RemoteAgentCreateSessionResponse,
    RemoteAgentCreateTerminalSessionResponse, RemoteAgentDeepLinkResolveResponse,
    RemoteAgentDetachRuntimeResponse, RemoteAgentDismissUiSurfaceResponse,
    RemoteAgentDownloadSessionCloneArtifactChunkResponse, RemoteAgentExecuteCommandResponse,
    RemoteAgentExportSessionCloneBundleResponse, RemoteAgentForkSessionResponse,
    RemoteAgentImportSessionCloneBundleResponse, RemoteAgentInterruptResponse,
    RemoteAgentMessageSubmissionResponse, RemoteAgentNativeSteeringSupportedResponse,
    RemoteAgentProjectionCapabilityResponse, RemoteAgentProjectionPreviewResponse,
    RemoteAgentProxyMcpAppBridgeResponse, RemoteAgentReadUiSurfaceHtmlResponse,
    RemoteAgentReadUiSurfaceSnapshotResponse, RemoteAgentRenameSessionResponse,
    RemoteAgentReplaceUserMessageResponse, RemoteAgentRequest,
    RemoteAgentResolveElicitationResponse, RemoteAgentResolvePermissionResponse,
    RemoteAgentRestartTerminalSessionResponse, RemoteAgentRuntimeEventsResponse,
    RemoteAgentRuntimeOptionsResponse, RemoteAgentRuntimeProbeCancelResponse,
    RemoteAgentRuntimeProbeGetResponse, RemoteAgentRuntimeProbeListResponse,
    RemoteAgentRuntimeProbeStartResponse, RemoteAgentRuntimeProcessSnapshotResponse,
    RemoteAgentRuntimeSelectionResponse, RemoteAgentRuntimeSnapshotResponse,
    RemoteAgentSendMessageResponse, RemoteAgentSessionActionResponse,
    RemoteAgentSessionDetailResponse, RemoteAgentSessionListResponse,
    RemoteAgentSessionTokenUsageResponse, RemoteAgentSessionTurnTokenUsageResponse,
    RemoteAgentSetDesiredRuntimeResponse, RemoteAgentSetUiSurfacePinnedResponse,
    RemoteAgentSteerMessageResponse, RemoteAgentSubmitUiSurfaceResponse,
    RemoteAgentSubscriptionQuotaListResponse, RemoteAgentSubscriptionQuotaResponse,
    RemoteAgentTimelineCursor, RemoteAgentTimelineDisplaySettingsResponse,
    RemoteAgentTimelineFetchResponse, RemoteAgentTimelineItemFetchResponse,
    RemoteAgentTurnIndexFetchResponse, RemoteAgentUnarchiveSessionResponse,
    RemoteAgentUploadSessionCloneArtifactChunkResponse, RemoteAgentUsageStatisticsResponse,
    RemoteAuditAction, RemoteAuditOutcome, RemoteAuditRecord, RemoteAuditTargetKind,
    RemoteAuthContext, RemoteAuthProof, RemoteCapabilitySummary, RemoteClaimPairingCodeRequest,
    RemoteClaimPairingCodeResponse, RemoteCreatePairingCodeRequest,
    RemoteCreatePairingCodeResponse, RemoteDeepLinkResolution, RemoteDeepLinkResolutionStatus,
    RemoteDeleteDeviceRequest, RemoteDeviceDetail, RemoteDevicePermissionLevel, RemoteDeviceRole,
    RemoteDeviceStatus, RemoteFileCopyResponse, RemoteFileCreateDirectoryResponse,
    RemoteFileDeleteResponse, RemoteFileReadHexSliceResponse, RemoteFileReadLinesWindowResponse,
    RemoteFileReadResponse, RemoteFileRenameResponse, RemoteFileSearchResponse,
    RemoteFileTreeResponse, RemoteFileWriteResponse, RemoteGitBlameResponse,
    RemoteGitBranchListResponse, RemoteGitCommitDetailResponse, RemoteGitCommitResponse,
    RemoteGitDiffResponse, RemoteGitHistoryResponse, RemoteGitMergeResponse,
    RemoteGitRebaseResponse, RemoteGitRemoteActionResponse, RemoteGitStashDetailResponse,
    RemoteGitStashResponse, RemoteGitStatusMutationResponse, RemoteGitStatusResponse,
    RemoteGitWorktreeCreateResponse, RemoteGitWorktreeEligibilityResponse,
    RemoteGitWorktreeMergePlanResponse, RemoteGitWorktreeOperationResponse,
    RemoteGitWorktreePreflightResponse, RemoteGitWorktreeReadinessResponse,
    RemoteGitWorktreeRenameBranchResponse, RemoteGitWorktreeSnapshotResponse,
    RemoteHandshakeResponse, RemoteHealthState, RemoteHealthStatus, RemoteLiveEventChannel,
    RemoteLiveEventEnvelope, RemoteOperationKind, RemotePairingCode, RemoteProtocolVersion,
    RemoteProviderFailoverRecommendationListResponse, RemoteProviderHealthSummaryListResponse,
    RemoteProviderInjectionPreviewResponse, RemoteProviderProfileListResponse,
    RemoteProviderRequest, RemoteProviderRunHealthProbesResponse,
    RemoteProviderUsageSummaryListResponse, RemoteRenameDeviceRequest, RemoteRequestEnvelope,
    RemoteResponseEnvelope, RemoteRestoreDeviceRequest, RemoteRevokeDeviceRequest,
    RemoteServiceInfo, RemoteSidebarOrganizationMutation, RemoteSidebarOrganizationResponse,
    RemoteSidebarOrganizationSnapshot, RemoteTerminalCreateResponse, RemoteTerminalKillResponse,
    RemoteTerminalListResponse, RemoteTerminalResizeResponse, RemoteTerminalSnapshotResponse,
    RemoteTerminalWriteResponse, RemoteWorkbenchBrowseDirectoriesResponse,
    RemoteWorkbenchDeleteProjectResponse, RemoteWorkbenchDeleteWorkspaceResponse,
    RemoteWorkbenchListWorkspacesResponse, RemoteWorkbenchOpenWorkspaceResponse,
    RemoteWorkbenchRenameProjectResponse, RemoteWorkbenchRequest,
    RemoteWorkbenchTemporarySessionRootResponse, RequestId, ResolveElicitationRequest,
    ResolvePermissionRequest, RuntimeLeaseRole, SessionRuntimeOptionCatalog, TerminalSession,
    TerminalStatus, TimelineLiveEvent, VibexError, VibexResult, VibexSessionId,
    WorkspaceAggregateStatus, WorkspaceId, WorkspaceMode, unix_timestamp_ms,
};
use vibex_db::{
    DbConnection, DbConnectionPool, GitSnapshotRepository, PooledDbConnection,
    RecentFileRepository, RemoteAuditRepository, RemoteDeviceRecord, RemoteDeviceRepository,
    RemotePairingCodeRecord, RemotePairingCodeRepository, RuntimeIdentityRepository,
    SessionRepository, TerminalSessionRepository, WorkspaceRepository,
};
#[cfg(test)]
use vibex_db::{apply_migrations, open_database};
use vibex_fs::WorkspaceFileService;
use vibex_terminal::TerminalManager;

mod bot;
pub use bot::RemoteBotService;
mod forge;
pub use forge::RemoteForgeService;
mod plugin;
mod team;
pub use team::RemoteTeamService;

mod identity;
pub use identity::{RemoteIdentity, RemoteIdentityStore};
mod catalog;
mod connection_auth;
use catalog::{CatalogChangeKind, CatalogDeltaPlan, RemoteCatalogLog};
mod gateway;
mod lan_pairing;
mod pairing_v2;
mod project_port;
mod zero_config_pairing;
pub use gateway::{
    ConnectedDeviceCapabilitySnapshot, DeviceRpcCallOutcome, GatewayEventTasks,
    GatewaySubscriptions, InboundDeviceEvent, InboundPhoneFrame, RelayAttachmentTasks,
    RelayRemoteOutbound, RemoteGateway, RemoteGatewayConfig, RemoteGatewayDeploymentMode,
    RemoteGatewayPairingRoutes, RemoteGatewayPeerLimits, RemoteGatewayStatus,
    RemoteGatewayTlsIdentity, RemoteGatewayTlsPolicy,
};
pub use zero_config_pairing::pinned_tls_certificate_base64;

pub type RemoteRouter = Router;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteServiceConfig {
    pub enabled: bool,
    pub bind_addr: String,
    pub service_name: String,
    pub server_version: String,
}

impl Default for RemoteServiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: "127.0.0.1:0".to_string(),
            service_name: "Vibex Remote".to_string(),
            server_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }
}

impl RemoteServiceConfig {
    pub fn loopback_disabled() -> Self {
        Self::default()
    }

    pub fn public_listener_enabled(&self) -> bool {
        self.bind_addr
            .split_once(':')
            .and_then(|(host, _)| host.parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_unspecified())
    }
}

#[derive(Clone)]
struct RemoteRouterState {
    config: RemoteServiceConfig,
    capabilities: RemoteCapabilitySummary,
    agent_manager: Option<Arc<AgentManager>>,
    timeline_display_settings: Option<Arc<dyn RemoteAgentTimelineDisplaySettingsSource>>,
    composer_drafts: Option<Arc<dyn RemoteAgentComposerDraftSource>>,
    runtime_selection: Option<Arc<RuntimeSelectionService>>,
    runtime_lifecycle: Option<Arc<RuntimeLifecycleService>>,
    message_submission: Option<Arc<MessageSubmissionCoordinator>>,
    runtime_catalog: Option<Arc<dyn RemoteRuntimeOptionCatalogSource>>,
    runtime_probes: Option<Arc<dyn RemoteAgentRuntimeProbeSource>>,
    agent_usage: Option<Arc<dyn RemoteAgentUsageSource>>,
    mcp_app_bridge: Option<Arc<dyn RemoteMcpAppBridgeSource>>,
    agent_auth_contexts: Option<Arc<dyn RemoteAgentAuthContextSource>>,
    scheduled_tasks: Option<Arc<dyn RemoteScheduledTaskSource>>,
    automation: Option<Arc<dyn RemoteAutomationSource>>,
    management_snapshot: Option<Arc<dyn RemoteManagementSnapshotSource>>,
    agent_install: Option<Arc<dyn RemoteAgentInstallSource>>,
    composer_commands: Option<Arc<dyn RemoteAgentCommandDiscoverySource>>,
    recovery: Option<Arc<dyn RemoteRecoverySource>>,
    lan_pairing: Option<Arc<dyn RemoteLanPairingSource>>,
    pairing_publications: Option<Arc<dyn RemotePairingRouteSource>>,
    sidebar_organization: Option<Arc<dyn RemoteSidebarOrganizationSource>>,
    team_service: Option<Arc<dyn RemoteTeamService>>,
    bot_service: Option<Arc<dyn RemoteBotService>>,
    forge_service: Option<Arc<dyn RemoteForgeService>>,
    browser_source: Option<Arc<dyn RemoteBrowserSource>>,
    phone_source: Option<Arc<dyn RemotePhoneSource>>,
    computer_source: Option<Arc<dyn RemoteComputerSource>>,
    office_source: Option<Arc<dyn RemoteOfficeSource>>,
    pdf_source: Option<Arc<dyn RemotePdfSource>>,
    data_source: Option<Arc<dyn RemoteDataSource>>,
    archive_source: Option<Arc<dyn RemoteArchiveSource>>,
    media_source: Option<Arc<dyn RemoteMediaSource>>,
    plugin_home_dir: Option<PathBuf>,
    plugin_change_observer: Option<Arc<dyn RemotePluginChangeObserver>>,
    workbench: Option<RemoteWorkbenchRuntime>,
    provider: Option<RemoteProviderRuntime>,
    /// Revision log of the root-session catalogue. Shared by every clone of the
    /// dispatcher, and with the gateway that publishes its `sidebar` events.
    catalog: Arc<RemoteCatalogLog>,
}

/// Callback notified whenever a paired remote client commits a mutating plugin
/// RPC so the host runtime can refresh local slots/themes and broadcast the
/// invalidation to all connected remote clients.
pub trait RemotePluginChangeObserver: Send + Sync {
    fn on_plugin_changed(&self, event: vibex_core::RemotePluginChangedEvent);
}

/// Authority-hosted embedded browser RPC + live binary screencast frame source.
#[async_trait]
pub trait RemoteBrowserSource: Send + Sync {
    async fn execute(
        &self,
        action: vibex_core::RemoteBrowserAction,
    ) -> VibexResult<serde_json::Value>;

    async fn subscribe_frames(
        &self,
        tab_id: vibex_core::BrowserTabId,
        quality: vibex_core::BrowserCaptureQuality,
    ) -> VibexResult<tokio::sync::mpsc::Receiver<(vibex_core::BrowserFrame, u64)>>;
}

/// Authority-hosted phone-control RPC + live downlink screen frame source.
#[async_trait]
pub trait RemotePhoneSource: Send + Sync {
    async fn execute(
        &self,
        action: vibex_core::RemotePhoneAction,
    ) -> VibexResult<serde_json::Value>;

    async fn subscribe_frames(
        &self,
        device_id: String,
    ) -> VibexResult<tokio::sync::mpsc::Receiver<vibex_core::PhoneLiveFrame>>;
}

/// Authority-hosted computer-use RPC + live binary desktop frame source.
#[async_trait]
pub trait RemoteComputerSource: Send + Sync {
    async fn execute(
        &self,
        action: vibex_core::RemoteComputerAction,
    ) -> VibexResult<serde_json::Value>;

    async fn subscribe_frames(
        &self,
        session_id: Option<vibex_core::ComputerSessionId>,
    ) -> VibexResult<tokio::sync::mpsc::Receiver<vibex_core::ComputerFrame>>;
}

/// Authority-hosted native Office document engine RPC source.
#[async_trait]
pub trait RemoteOfficeSource: Send + Sync {
    async fn execute(
        &self,
        action: vibex_core::RemoteOfficeAction,
    ) -> VibexResult<serde_json::Value>;
}

/// Authority-hosted paged PDF document RPC source.
#[async_trait]
pub trait RemotePdfSource: Send + Sync {
    async fn execute(&self, action: vibex_core::RemotePdfAction) -> VibexResult<serde_json::Value>;
}

/// Authority-hosted structured data workbench (`CSV`/`TSV`/`SQLite`/`Parquet`) RPC source.
#[async_trait]
pub trait RemoteDataSource: Send + Sync {
    async fn execute(&self, action: vibex_core::RemoteDataAction)
    -> VibexResult<serde_json::Value>;
}

/// Authority-hosted bounded archive inspector & extractor RPC source.
#[async_trait]
pub trait RemoteArchiveSource: Send + Sync {
    async fn execute(
        &self,
        action: vibex_core::RemoteArchiveAction,
    ) -> VibexResult<serde_json::Value>;
}

/// Authority-hosted native media workbench RPC & authenticated HTTP 206 stream source.
#[async_trait]
pub trait RemoteMediaSource: Send + Sync {
    async fn execute(
        &self,
        action: vibex_core::RemoteMediaAction,
    ) -> VibexResult<serde_json::Value>;

    fn resolve_stream_target(
        &self,
        token: &str,
    ) -> Option<vibex_media_engine::http_range::ResolvedStreamTarget>;
}

#[async_trait]
pub trait RemoteRuntimeOptionCatalogSource: Send + Sync {
    async fn list_runtime_options(&self) -> VibexResult<SessionRuntimeOptionCatalog>;

    /// Discovers the model catalogue the Agent's own CLI advertises. The
    /// bridge runs on the authority, so it performs the discovery.
    async fn discover_agent_owned_model_catalog(
        &self,
        agent_id: vibex_core::AgentId,
        provider_profile_id: vibex_core::ProviderProfileId,
    ) -> VibexResult<Vec<vibex_core::ProviderConfiguredModel>>;

    /// Runs the one-time Agent-owned runtime option probe. The catalog service
    /// owns the probe guard and the snapshot cache, so the authority must
    /// perform it in-process.
    async fn probe_agent_runtime_options(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentRuntimeOptionProbeResult>;
}

#[async_trait]
pub trait RemoteAgentTimelineDisplaySettingsSource: Send + Sync {
    async fn timeline_display_settings(
        &self,
    ) -> VibexResult<vibex_core::AgentTimelineDisplaySettings>;

    async fn set_timeline_display_settings(
        &self,
        _settings: vibex_core::AgentTimelineDisplaySettings,
    ) -> VibexResult<vibex_core::AgentTimelineDisplaySettings> {
        Err(VibexError::capability(
            "remote_timeline_display_settings_write_unavailable",
            "updating timeline display settings is not available on this service",
        ))
    }
}

/// Live mirror of unsent Desktop composer drafts, keyed by session id.
#[async_trait]
pub trait RemoteAgentComposerDraftSource: Send + Sync {
    async fn composer_draft(&self, session_id: &VibexSessionId) -> VibexResult<Option<String>>;

    async fn set_composer_draft(
        &self,
        _session_id: &VibexSessionId,
        _draft: Option<String>,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "remote_composer_draft_write_unavailable",
            "updating composer drafts is not available on this service",
        ))
    }
}

/// The Desktop shell owns the sidebar tree, so the service does not read it
/// from disk; it asks the running Desktop, which applies compact-client changes
/// through the same transitions a local drag takes.
#[async_trait]
pub trait RemoteSidebarOrganizationSource: Send + Sync {
    async fn sidebar_organization(&self) -> VibexResult<RemoteSidebarOrganizationSnapshot>;

    async fn mutate_sidebar_organization(
        &self,
        mutation: RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> VibexResult<RemoteSidebarOrganizationSnapshot>;
}

#[async_trait]
pub trait RemoteAgentAuthContextSource: Send + Sync {
    /// Persists the credentials collected by an Agent sign-in method.
    async fn update_agent_auth_environment(
        &self,
        request: vibex_core::AgentAuthEnvironmentUpdateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile>;

    async fn list_auth_contexts(&self) -> VibexResult<Vec<vibex_core::AgentAuthContext>>;

    async fn list_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthCatalog>;

    async fn ensure_default_auth_context(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthContext>;

    async fn refresh_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthCatalog>;

    async fn authenticate_context(
        &self,
        request: vibex_core::AgentAuthContextAuthenticateRequest,
    ) -> VibexResult<vibex_core::AgentAuthContextAuthenticateResult>;

    async fn get_authentication_operation(
        &self,
        operation_id: vibex_core::AgentAuthenticationOperationId,
    ) -> VibexResult<vibex_core::AgentAuthenticationOperation>;

    async fn forward_auth_callback(
        &self,
        request: vibex_core::AgentAuthCallbackForwardRequest,
    ) -> VibexResult<vibex_core::AgentAuthCallbackForwardResponse>;

    async fn cancel_authentication(
        &self,
        request: vibex_core::AgentAuthContextCancelAuthenticationRequest,
    ) -> VibexResult<vibex_core::AgentAuthContextMutationResult>;

    async fn verify_context(
        &self,
        request: vibex_core::AgentAuthContextVerifyRequest,
    ) -> VibexResult<vibex_core::AgentAuthContextMutationResult>;

    async fn refresh_models(
        &self,
        request: vibex_core::AgentAuthContextRefreshModelsRequest,
    ) -> VibexResult<vibex_core::AgentAuthContextMutationResult>;

    async fn logout_preview(
        &self,
        auth_context_id: vibex_core::AgentAuthContextId,
    ) -> VibexResult<vibex_core::AgentAuthContextLogoutPreview>;

    async fn logout(
        &self,
        request: vibex_core::AgentAuthContextLogoutRequest,
    ) -> VibexResult<vibex_core::AgentAuthContextMutationResult>;
}

#[async_trait]
pub trait RemoteAgentRuntimeProbeSource: Send + Sync {
    async fn start_runtime_probe(
        &self,
        request: vibex_core::AgentRuntimeProbeStartRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord>;

    async fn get_runtime_probe(
        &self,
        probe_id: vibex_core::AgentRuntimeProbeId,
    ) -> VibexResult<Option<vibex_core::AgentRuntimeProbeRecord>>;

    async fn list_runtime_probes(
        &self,
        request: vibex_core::AgentRuntimeProbeListRequest,
    ) -> VibexResult<Vec<vibex_core::AgentRuntimeProbeRecord>>;

    async fn cancel_runtime_probe(
        &self,
        request: vibex_core::AgentRuntimeProbeCancelRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord>;
}

/// Authority-side Agent usage consumed by the gateway.
///
/// The live per-session snapshot merges the runtime attachment with persisted
/// usage facts, and the Usage view reads aggregated statistics. Both live in
/// the runtime's usage service, so the runtime installs this source and the
/// headless seat serves exactly the same data as a desktop authority.
#[async_trait]
pub trait RemoteAgentUsageSource: Send + Sync {
    async fn session_token_usage(
        &self,
        session_id: &vibex_core::VibexSessionId,
    ) -> VibexResult<Option<vibex_core::AgentTokenUsage>>;

    async fn session_turn_token_usage(
        &self,
        _session_id: &vibex_core::VibexSessionId,
    ) -> VibexResult<Vec<vibex_core::AgentSessionTurnTokenUsage>> {
        Ok(Vec::new())
    }

    async fn usage_statistics(
        &self,
        request: vibex_core::AgentUsageStatisticsRequest,
    ) -> VibexResult<vibex_core::AgentUsageStatistics>;

    async fn agent_subscription_quota(
        &self,
        agent_id: &vibex_core::AgentId,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuota>;

    async fn list_agent_subscription_quotas(
        &self,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuotaList>;
}

/// Authority-side MCP Apps (SEP-1865) bridge proxy consumed by the gateway.
#[async_trait]
pub trait RemoteMcpAppBridgeSource: Send + Sync {
    async fn proxy_mcp_app_bridge(
        &self,
        request: McpAppBridgeRequest,
    ) -> VibexResult<McpAppBridgeResponse>;
}

/// Authority-side scheduled-task management consumed by the gateway.
///
/// `vibex-remote` sits below `vibex-desktop-runtime`, so it cannot construct the
/// runtime's management handles itself. The runtime installs this source, which
/// keeps one implementation for both the local and headless seats.
#[async_trait]
pub trait RemoteScheduledTaskSource: Send + Sync {
    async fn list(
        &self,
        request: vibex_core::ScheduledTaskListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTask>>;

    async fn create(
        &self,
        request: vibex_core::ScheduledTaskCreateRequest,
    ) -> VibexResult<vibex_core::ScheduledTask>;

    async fn update(
        &self,
        request: vibex_core::ScheduledTaskUpdateRequest,
    ) -> VibexResult<vibex_core::ScheduledTask>;

    async fn set_status(
        &self,
        task_id: &vibex_core::ScheduledTaskId,
        paused: bool,
    ) -> VibexResult<vibex_core::ScheduledTask>;

    async fn delete(&self, task_id: &vibex_core::ScheduledTaskId) -> VibexResult<()>;

    async fn list_runs(
        &self,
        request: vibex_core::ScheduledTaskRunListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTaskRun>>;

    async fn list_attention(
        &self,
        request: vibex_core::ScheduledTaskAttentionListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTaskAttentionSummary>>;

    async fn list_audit(
        &self,
        request: vibex_core::ScheduledTaskAuditListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTaskAuditRecord>>;

    /// Claims one due task through the same atomic path the scheduler uses.
    async fn claim_due(
        &self,
        task_id: &vibex_core::ScheduledTaskId,
        now_ms: i64,
    ) -> VibexResult<Option<vibex_core::ScheduledTaskRun>>;
}

/// Authority-side automation management consumed by the gateway.
///
/// Installed by the runtime for the same reason as `RemoteScheduledTaskSource`:
/// `vibex-remote` cannot construct the runtime's automation handle itself.
#[async_trait]
pub trait RemoteAutomationSource: Send + Sync {
    async fn list_graphs(
        &self,
        request: vibex_core::AutomationGraphListRequest,
    ) -> VibexResult<Vec<vibex_core::AutomationGraph>>;

    async fn create_graph(
        &self,
        request: vibex_core::AutomationGraphCreateRequest,
    ) -> VibexResult<vibex_core::AutomationGraph>;

    async fn update_graph(
        &self,
        request: vibex_core::AutomationGraphUpdateRequest,
    ) -> VibexResult<vibex_core::AutomationGraph>;

    async fn replace_definition(
        &self,
        request: vibex_core::AutomationGraphDefinitionUpdateRequest,
    ) -> VibexResult<vibex_core::AutomationGraph>;

    async fn set_status(
        &self,
        graph_id: &vibex_core::AutomationGraphId,
        status: vibex_core::AutomationGraphStatus,
    ) -> VibexResult<vibex_core::AutomationGraph>;

    async fn archive_graph(
        &self,
        graph_id: &vibex_core::AutomationGraphId,
    ) -> VibexResult<vibex_core::AutomationGraph>;

    async fn list_runs(
        &self,
        request: vibex_core::AutomationRunListRequest,
    ) -> VibexResult<Vec<vibex_core::AutomationRun>>;

    async fn list_steps(
        &self,
        request: vibex_core::AutomationRunStepListRequest,
    ) -> VibexResult<Vec<vibex_core::AutomationRunStep>>;

    async fn start_run(
        &self,
        request: vibex_core::AutomationRunStartRequest,
    ) -> VibexResult<vibex_core::AutomationRun>;

    async fn resume_run(
        &self,
        request: vibex_core::AutomationRunResumeRequest,
    ) -> VibexResult<vibex_core::AutomationRun>;

    async fn cancel_run(
        &self,
        request: vibex_core::AutomationRunCancelRequest,
    ) -> VibexResult<vibex_core::AutomationRun>;
}

/// Authority-side Config Center read bundle.
///
/// Installed by the runtime for the same reason as the other source traits:
/// `vibex-remote` cannot reach the runtime's management handles itself.
/// Authority-side managed-Agent installation.
///
/// The install service lives on the runtime's agent handle, which the gateway
/// cannot reach, so the runtime installs this source.
#[async_trait]
pub trait RemoteAgentInstallSource: Send + Sync {
    async fn install_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState>;

    async fn rollback_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState>;

    async fn check_managed_agent_update(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState>;

    async fn uninstall_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState>;

    async fn delete_agent_auth_catalog(&self, agent_id: vibex_core::AgentId) -> VibexResult<()>;
}

/// Authority-side composer command discovery.
///
/// The Agent catalogue, the workspace file tree and the Skills all live with
/// the authority, so the client asks it to resolve a trigger instead of
/// re-deriving the list.
#[async_trait]
pub trait RemoteAgentCommandDiscoverySource: Send + Sync {
    async fn discover_commands(
        &self,
        request: vibex_core::AgentCommandDiscoverRequest,
    ) -> VibexResult<vibex_core::AgentCommandDiscovery>;
}

/// Authority-side diagnostic export and database backup.
///
/// Both operations write to the authority's home directory, which the gateway
/// cannot reach, so the runtime installs this source.
#[async_trait]
pub trait RemoteRecoverySource: Send + Sync {
    async fn export_diagnostics(
        &self,
        payload: vibex_core::DiagnosticExportPayload,
    ) -> VibexResult<vibex_core::DiagnosticExportOutcome>;

    async fn backup_create(
        &self,
        payload: vibex_core::BackupCreatePayload,
    ) -> VibexResult<vibex_core::BackupCreateOutcome>;

    async fn backup_inspect(
        &self,
        payload: vibex_core::BackupInspectPayload,
    ) -> VibexResult<vibex_core::BackupInspectOutcome>;

    async fn backup_restore(
        &self,
        payload: vibex_core::BackupRestorePayload,
    ) -> VibexResult<vibex_core::BackupRestoreOutcome>;
}

/// LAN pairing windows, driven by the runtime that owns the advertisement.
///
/// A window is more than an offer: the runtime must publish an mDNS
/// advertisement naming its Direct route, hold the requests that arrive, and
/// take the advertisement down again. The advertiser lives in the runtime, and
/// `vibex-remote` sits below it, so the runtime installs this source and the
/// gateway routes the device operations through it. One implementation then
/// serves the local seat and a paired client on the network alike.
#[async_trait]
pub trait RemoteLanPairingSource: Send + Sync {
    /// Opens a window, or answers the window already open.
    async fn start_lan_pairing_window(
        &self,
        permission_level: vibex_core::RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot>;

    /// Opens a window that brings its own listener and handshake, so it does not
    /// need a published Direct route first.
    ///
    /// Only the verbs differ: the window it returns is the one
    /// [`Self::lan_pairing_window`] reports and the one
    /// [`Self::decide_lan_pairing_request`] settles. A client opens one window
    /// at a time, so a source with both bootstraps answers for whichever is up.
    async fn start_zero_config_lan_pairing(
        &self,
        permission_level: vibex_core::RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot>;

    /// Whether this source can open the zero-config window at all.
    ///
    /// Asked so the gateway advertises the verb only where it exists, rather
    /// than letting a client find out by being refused.
    fn supports_zero_config_lan_pairing(&self) -> bool;

    /// The window being advertised, or `None` when there is none.
    async fn lan_pairing_window(
        &self,
    ) -> VibexResult<Option<vibex_core::RemoteLanPairingWindowSnapshot>>;

    async fn decide_lan_pairing_request(
        &self,
        request_id: &vibex_core::RequestId,
        approve: bool,
    ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot>;

    /// Takes the advertisement down. Cancelling a window that is already gone
    /// is not an error: the caller wanted it stopped, and it is.
    async fn cancel_lan_pairing_window(&self) -> VibexResult<()>;
}

/// The ways this runtime publishes itself, as the client reads them.
///
/// An offer needs a published route underneath it, and the offer's own error
/// (`remote_pairing_routes_unavailable`) says only that none exists. This source
/// is how a client learns *which* routes there are and what is wrong with the
/// ones that are down, so a page with nothing to pair can explain itself instead
/// of showing an empty state.
///
/// Read-only by design. Switching one of these on moves a Tailscale Serve
/// config, binds a port, or enrolls a relay — decisions that belong to whoever
/// is sitting in front of the machine, not to a client that may be reaching it
/// over the route it is about to change. The Desktop Remote Access page owns
/// them; this only reports.
#[async_trait]
pub trait RemotePairingRouteSource: Send + Sync {
    /// One entry per publishing method, including the ones that are switched
    /// off: an omitted method is indistinguishable from one this runtime does
    /// not have, and those are different answers.
    async fn pairing_publications(
        &self,
    ) -> VibexResult<Vec<vibex_core::RemotePairingPublicationSummary>>;

    async fn remote_connectivity_snapshot(
        &self,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "remote connectivity controls are unavailable on this runtime",
        ))
    }

    async fn enable_remote_connectivity_method(
        &self,
        _request: vibex_core::RemoteConnectivityEnableRequest,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "remote connectivity controls are unavailable on this runtime",
        ))
    }

    async fn disable_remote_connectivity_method(
        &self,
        _method: vibex_core::RemoteConnectivityMethod,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "remote connectivity controls are unavailable on this runtime",
        ))
    }

    async fn repair_remote_connectivity_method(
        &self,
        _method: vibex_core::RemoteConnectivityMethod,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "remote connectivity controls are unavailable on this runtime",
        ))
    }

    async fn disable_all_remote_connectivity(
        &self,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "remote connectivity controls are unavailable on this runtime",
        ))
    }

    async fn set_local_clients_enabled(
        &self,
        _enabled: bool,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "local client listener controls are unavailable on this runtime",
        ))
    }

    async fn probe_relay_info(
        &self,
        _origin: String,
    ) -> VibexResult<vibex_core::RelayPublicationInfo> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "relay info probing is unavailable on this runtime",
        ))
    }

    async fn record_claimed_pairing_entry(
        &self,
        _request: vibex_core::RemoteConnectivityClaimedEntryRequest,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        Err(VibexError::capability(
            "remote_connectivity_unavailable",
            "remote connectivity controls are unavailable on this runtime",
        ))
    }
}

#[async_trait]
pub trait RemoteManagementSnapshotSource: Send + Sync {
    async fn management_snapshot(
        &self,
        default_scope: vibex_core::ProviderProfileDefaultScope,
        refresh_agent_versions: bool,
    ) -> VibexResult<vibex_core::RemoteProviderManagementSnapshot>;

    /// The catalogue's suggestion for one model, when one is cached.
    async fn model_capability_suggestion(
        &self,
        request: vibex_core::ModelCapabilitySuggestionRequest,
    ) -> VibexResult<Option<vibex_core::GatewayCapabilitySuggestion>>;

    /// The models one catalogue entry offers, for a new Provider to start with.
    async fn catalog_offered_models(
        &self,
        request: vibex_core::CatalogOfferedModelsRequest,
    ) -> VibexResult<Vec<vibex_core::CatalogOfferedModel>>;

    /// The catalogue's canonical id for each requested model, in order.
    async fn model_canonical_ids(
        &self,
        request: vibex_core::ModelCanonicalIdsRequest,
    ) -> VibexResult<Vec<vibex_core::ModelCanonicalId>>;

    /// Reads the local model gateway's surface.
    async fn model_gateway_snapshot(&self) -> VibexResult<vibex_core::GatewaySnapshot>;

    /// Writes the gateway's Key-level policy, not its upstream list.
    async fn update_model_gateway_settings(
        &self,
        request: vibex_core::GatewaySettingsUpdateRequest,
    ) -> VibexResult<vibex_core::GatewaySnapshot>;

    /// Adds one API key to a shared Provider.
    async fn add_model_provider_credential(
        &self,
        request: vibex_core::AddModelProviderCredentialRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile>;

    /// Removes one API key from a shared Provider.
    async fn remove_model_provider_credential(
        &self,
        request: vibex_core::RemoveModelProviderCredentialRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile>;

    /// Turns the gateway on or off.
    ///
    /// Off stops the listener, so every bound route group becomes unusable and
    /// each Agent falls back to its direct Provider.
    async fn set_model_gateway_enabled(
        &self,
        enabled: bool,
    ) -> VibexResult<vibex_core::GatewaySnapshot>;

    /// The retired per-Agent gateway switch; answers a readable refusal.
    async fn set_model_gateway_agent(
        &self,
        request: vibex_core::GatewayAgentUpdateRequest,
    ) -> VibexResult<vibex_core::GatewaySnapshot>;

    /// Answers a failover prompt the gateway is holding a request on.
    ///
    /// Returns false when the prompt had already expired, which settles the
    /// request with its default rather than failing the caller.
    async fn answer_model_gateway_failover(
        &self,
        prompt_id: vibex_core::RequestId,
        answer: vibex_core::GatewayFailoverAnswer,
    ) -> VibexResult<bool>;

    /// Lists one bounded page of the gateway's metadata-only request ledger.
    async fn model_gateway_requests(
        &self,
        query: vibex_core::GatewayRequestQuery,
    ) -> VibexResult<Vec<vibex_core::GatewayRequestSummary>>;

    /// Clears the gateway's request ledger.
    async fn clear_model_gateway_requests(&self) -> VibexResult<usize>;

    /// Reads the live Operator Access listener status and active configuration.
    async fn operator_status(&self) -> VibexResult<vibex_core::OperatorStatusSnapshot> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Updates Operator Access listener configuration and rebinds dynamically.
    async fn update_operator_config(
        &self,
        _config: vibex_core::OperatorConfig,
    ) -> VibexResult<vibex_core::OperatorStatusSnapshot> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Lists Operator Access principals (metadata only; token secrets are never persisted).
    async fn list_operator_principals(&self) -> VibexResult<Vec<vibex_core::OperatorPrincipal>> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Issues a new Operator Access principal and one-time bearer token secret.
    async fn issue_operator_token(
        &self,
        _request: vibex_core::OperatorIssueTokenRequest,
    ) -> VibexResult<vibex_core::OperatorIssuedToken> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Rotates a principal's bearer token with an overlap grace window.
    async fn rotate_operator_token(
        &self,
        _request: vibex_core::OperatorRotateTokenRequest,
    ) -> VibexResult<vibex_core::OperatorIssuedToken> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Updates an Operator Access principal's scopes, allowlists, rate limit, or policy.
    async fn update_operator_principal(
        &self,
        _request: vibex_core::OperatorUpdatePrincipalRequest,
    ) -> VibexResult<vibex_core::OperatorPrincipal> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Revokes an Operator Access principal and terminates active tokens/streams.
    async fn revoke_operator_principal(
        &self,
        _principal_id: vibex_core::OperatorPrincipalId,
    ) -> VibexResult<vibex_core::OperatorPrincipal> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Permanently deletes a revoked Operator Access principal while preserving audit history.
    async fn delete_operator_principal(
        &self,
        _principal_id: vibex_core::OperatorPrincipalId,
    ) -> VibexResult<vibex_core::OperatorPrincipal> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Reveals the stored bearer secret for an active Operator Access principal.
    async fn reveal_operator_token_secret(
        &self,
        _principal_id: vibex_core::OperatorPrincipalId,
    ) -> VibexResult<vibex_core::OperatorTokenSecret> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    /// Queries the Operator Access structured audit ledger.
    async fn list_operator_audit(
        &self,
        _request: vibex_core::OperatorAuditListRequest,
    ) -> VibexResult<Vec<vibex_core::OperatorAuditRecord>> {
        Err(VibexError::capability(
            "remote_operator_unavailable",
            "operator access management is not available on this service",
        ))
    }

    async fn delete_model_provider_profile(
        &self,
        _profile_id: vibex_core::ModelProviderProfileId,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "remote_provider_management_unavailable",
            "deleting shared model providers is not available on this service",
        ))
    }

    async fn model_gateway_inflight(&self) -> VibexResult<Vec<vibex_core::GatewayInflight>> {
        Err(VibexError::capability(
            "remote_model_gateway_unavailable",
            "model gateway inflight status is not available on this service",
        ))
    }

    async fn list_model_routes(&self) -> VibexResult<Vec<vibex_core::ModelRoute>> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn list_all_agent_model_route_bindings(
        &self,
    ) -> VibexResult<Vec<vibex_core::AgentModelRouteBinding>> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model route bindings are not available on this service",
        ))
    }

    async fn create_model_route(
        &self,
        _route: vibex_core::ModelRoute,
    ) -> VibexResult<vibex_core::ModelRoute> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn update_model_route(
        &self,
        _request: vibex_core::ModelRouteUpdateRequest,
    ) -> VibexResult<vibex_core::ModelRoute> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn delete_model_route(
        &self,
        _request: vibex_core::ModelRouteDeleteRequest,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn bind_agent_model_route(
        &self,
        _request: vibex_core::AgentModelRouteBindRequest,
    ) -> VibexResult<vibex_core::AgentModelRouteBinding> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn unbind_agent_model_route(
        &self,
        _request: vibex_core::AgentModelRouteUnbindRequest,
    ) -> VibexResult<bool> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn set_agent_default_model_route(
        &self,
        _request: vibex_core::AgentModelRouteDefaultRequest,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "remote_model_routes_unavailable",
            "model routes are not available on this service",
        ))
    }

    async fn model_catalog_status(&self) -> VibexResult<vibex_core::ModelCatalogStatus> {
        Err(VibexError::capability(
            "remote_model_catalog_unavailable",
            "model catalogue status is not available on this service",
        ))
    }

    async fn refresh_model_catalog(&self) -> VibexResult<vibex_core::ModelCatalogStatus> {
        Err(VibexError::capability(
            "remote_model_catalog_unavailable",
            "refreshing the model catalogue is not available on this service",
        ))
    }

    async fn test_model_provider_proxy(
        &self,
        _request: vibex_core::ModelProviderProxyTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        Err(VibexError::capability(
            "remote_provider_management_unavailable",
            "testing provider proxy routes is not available on this service",
        ))
    }

    async fn probe_model_provider_endpoints(
        &self,
        _request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> VibexResult<vibex_core::ModelProviderEndpointProbeResponse> {
        Err(VibexError::capability(
            "remote_provider_management_unavailable",
            "probing provider endpoints is not available on this service",
        ))
    }

    async fn get_agent_model_provider_profile_detail(
        &self,
        _request: vibex_core::AgentModelProviderProfileDetailRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        Err(VibexError::capability(
            "remote_provider_management_unavailable",
            "reading agent provider profile detail is not available on this service",
        ))
    }

    async fn helper_complete(
        &self,
        _request: vibex_core::HelperCompletionRequest,
    ) -> VibexResult<vibex_core::HelperCompletion> {
        Err(VibexError::capability(
            vibex_core::HELPER_UNAVAILABLE,
            "Helper AI is not available on this service",
        ))
    }

    async fn speech_status(&self) -> VibexResult<vibex_core::DesktopSpeechStatus> {
        Err(VibexError::capability(
            "speech_status_unavailable",
            "speech status is not available on this service",
        ))
    }

    async fn prepare_speech(&self) -> VibexResult<bool> {
        Err(VibexError::capability(
            "speech_prepare_unavailable",
            "speech pre-warming is not available on this service",
        ))
    }

    async fn transcribe_audio(
        &self,
        _request: vibex_core::TranscribeAudioRequest,
    ) -> VibexResult<vibex_core::TranscribeAudioResponse> {
        Err(VibexError::capability(
            "speech_transcribe_unavailable",
            "speech transcription is not available on this service",
        ))
    }

    async fn relay_status(&self) -> VibexResult<vibex_core::RelayStatusSummary> {
        Err(VibexError::capability(
            "remote_relay_status_unavailable",
            "relay status is not available on this service",
        ))
    }

    async fn list_im_channels(&self) -> VibexResult<Vec<vibex_core::ImChannelSummary>> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn create_im_channel(
        &self,
        _draft: vibex_core::ImChannelDraft,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn set_im_channel_enabled(
        &self,
        _request: vibex_core::ImChannelEnabledRequest,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn set_im_channel_bot_token(
        &self,
        _request: vibex_core::ImChannelSecretUpdateRequest,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn set_im_channel_app_secret(
        &self,
        _request: vibex_core::ImChannelAppSecretUpdateRequest,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn delete_im_channel(&self, _channel_id: vibex_core::ImChannelId) -> VibexResult<()> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn set_im_channel_default_session(
        &self,
        _request: vibex_core::ImChannelDefaultSessionUpdate,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn set_im_channel_event_filter(
        &self,
        _request: vibex_core::ImChannelEventFilterUpdate,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn set_im_channel_locale(
        &self,
        _request: vibex_core::ImChannelLocaleUpdate,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn test_im_channel(
        &self,
        _channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<vibex_core::ImChannelTestReport> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn create_im_pairing_code(
        &self,
        _request: vibex_core::ImPairingRequest,
    ) -> VibexResult<vibex_core::ImPairingCodeInfo> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn list_im_principals(
        &self,
        _channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<Vec<vibex_core::ImPrincipalSummary>> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn revoke_im_principal(
        &self,
        _principal_id: vibex_core::ImPrincipalId,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn list_im_bindings(
        &self,
        _channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<Vec<vibex_core::ImBindingSummary>> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn revoke_im_binding(&self, _binding_id: vibex_core::ImBindingId) -> VibexResult<()> {
        Err(VibexError::capability(
            "im_channels_unavailable",
            "IM channels are not available on this service",
        ))
    }

    async fn list_compute_workers(
        &self,
        _refresh_statuses: bool,
    ) -> VibexResult<Vec<vibex_core::ComputeWorkerSummary>> {
        Err(VibexError::capability(
            "compute_workers_unavailable",
            "Compute workers are not available on this service",
        ))
    }

    async fn list_compute_jobs(
        &self,
        _limit: usize,
    ) -> VibexResult<Vec<vibex_core::ComputeJobSummary>> {
        Err(VibexError::capability(
            "compute_workers_unavailable",
            "Compute workers are not available on this service",
        ))
    }

    async fn set_compute_worker_enabled(
        &self,
        _device_id: String,
        _enabled: bool,
    ) -> VibexResult<()> {
        Err(VibexError::capability(
            "compute_workers_unavailable",
            "Compute workers are not available on this service",
        ))
    }

    async fn cancel_compute_job(
        &self,
        _job_id: String,
        _reason: String,
    ) -> VibexResult<vibex_core::ComputeJobSummary> {
        Err(VibexError::capability(
            "compute_workers_unavailable",
            "Compute workers are not available on this service",
        ))
    }

    async fn create_compute_worker_pairing_code(
        &self,
        _ttl_ms: Option<u32>,
    ) -> VibexResult<vibex_core::ComputeWorkerPairingCodeResponse> {
        Err(VibexError::capability(
            "compute_workers_unavailable",
            "Compute workers are not available on this service",
        ))
    }

    async fn storage_usage(&self) -> VibexResult<vibex_core::StorageUsage> {
        Err(VibexError::capability(
            "storage_unavailable",
            "Runtime storage inspection is not available on this service",
        ))
    }

    async fn clear_storage(
        &self,
        _kind: vibex_core::StorageCleanupKind,
    ) -> VibexResult<vibex_core::StorageCleanupReport> {
        Err(VibexError::capability(
            "storage_unavailable",
            "Runtime storage cleanup is not available on this service",
        ))
    }

    async fn get_network_proxy(&self) -> VibexResult<vibex_core::RuntimeNetworkProxyConfig> {
        Err(VibexError::capability(
            "network_proxy_unavailable",
            "Runtime network proxy settings are not available on this service",
        ))
    }

    async fn set_network_proxy(
        &self,
        _config: vibex_core::RuntimeNetworkProxyConfig,
    ) -> VibexResult<vibex_core::RuntimeNetworkProxyConfig> {
        Err(VibexError::capability(
            "network_proxy_unavailable",
            "Runtime network proxy settings are not available on this service",
        ))
    }

    async fn test_network_proxy(
        &self,
        _config: vibex_core::RuntimeNetworkProxyConfig,
    ) -> VibexResult<vibex_core::RuntimeNetworkProxyTestResult> {
        Err(VibexError::capability(
            "network_proxy_unavailable",
            "Runtime network proxy probe is not available on this service",
        ))
    }

    async fn agent_update_snapshot(&self) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update status is not available on this service",
        ))
    }

    async fn agent_update_settings(&self) -> VibexResult<vibex_core::AgentUpdateSettings> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update settings are not available on this service",
        ))
    }

    async fn set_agent_update_settings(
        &self,
        _settings: vibex_core::AgentUpdateSettings,
    ) -> VibexResult<vibex_core::AgentUpdateSettings> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update settings are not available on this service",
        ))
    }

    async fn check_all_agent_updates(
        &self,
        _reason: vibex_core::AgentUpdateCheckReason,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update checks are not available on this service",
        ))
    }

    async fn update_all_agents(&self) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent updates are not available on this service",
        ))
    }

    async fn update_agent(
        &self,
        _agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent updates are not available on this service",
        ))
    }

    async fn rollback_agent(
        &self,
        _agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent rollback is not available on this service",
        ))
    }

    async fn skip_agent_version(
        &self,
        _agent_id: vibex_core::AgentId,
        _version: String,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update actions are not available on this service",
        ))
    }

    async fn cancel_pending_agent_update(
        &self,
        _agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update actions are not available on this service",
        ))
    }

    async fn dismiss_completed_agent_updates(
        &self,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        Err(VibexError::capability(
            "agent_updates_unavailable",
            "Managed Agent update actions are not available on this service",
        ))
    }
}

/// Managed-worktree lifecycle consumed by the gateway.
///
/// `vibex-remote` sits below `vibex-desktop-runtime`, so it cannot construct
/// the worktree coordinator itself. The runtime installs this source, which
/// keeps one implementation for the local and headless seats.
#[async_trait]
pub trait RemoteWorktreeLifecycleSource: Send + Sync {
    async fn create_worktree(
        &self,
        request: vibex_core::GitWorktreeCreateRequest,
        expected_revision: Option<String>,
        request_id: vibex_core::RequestId,
        idempotency_key: Option<String>,
    ) -> VibexResult<vibex_core::GitWorktreeCreateResult>;

    async fn set_readiness(
        &self,
        request: vibex_core::GitWorktreeReadinessRequest,
    ) -> VibexResult<vibex_core::GitWorktreeReadinessRecord>;

    async fn merge_plan(
        &self,
        request: vibex_core::GitWorktreeMergeRequest,
    ) -> VibexResult<vibex_core::GitWorktreeMergePlan>;

    async fn merge(
        &self,
        request: vibex_core::GitWorktreeMergeRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn resolve_conflict(
        &self,
        request: vibex_core::GitWorktreeConflictResolveRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn stage_conflicts(
        &self,
        request: vibex_core::GitWorktreeConflictStageRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn bind_assistance_session(
        &self,
        request: vibex_core::GitWorktreeAssistanceSessionRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn continue_merge(
        &self,
        request: vibex_core::GitWorktreeOperationRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn abort_merge(
        &self,
        request: vibex_core::GitWorktreeOperationRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn archive_preflight(
        &self,
        request: vibex_core::GitWorktreeArchiveRequest,
    ) -> VibexResult<vibex_core::GitWorktreeDestructivePreflight>;

    async fn archive(
        &self,
        request: vibex_core::GitWorktreeArchiveRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn restore_preflight(
        &self,
        request: vibex_core::GitWorktreeRestoreRequest,
    ) -> VibexResult<vibex_core::GitWorktreeDestructivePreflight>;

    async fn restore(
        &self,
        request: vibex_core::GitWorktreeRestoreRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;

    async fn discard_preflight(
        &self,
        request: vibex_core::GitWorktreeDiscardRequest,
    ) -> VibexResult<vibex_core::GitWorktreeDestructivePreflight>;

    async fn discard(
        &self,
        request: vibex_core::GitWorktreeDiscardRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord>;
}

#[async_trait]
pub trait RemoteWorktreeSnapshotSource: Send + Sync {
    async fn worktree_eligibility(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<vibex_core::GitProjectEligibility>;

    async fn worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<vibex_core::GitWorktreeLifecycleSnapshot>;

    async fn worktree_rename_branch(
        &self,
        workspace_id: WorkspaceId,
        new_branch: &str,
    ) -> VibexResult<()>;
}

#[derive(Clone)]
pub struct RemoteDispatcher {
    state: RemoteRouterState,
}

#[derive(Clone)]
pub struct RemoteWorkbenchRuntime {
    db_path: PathBuf,
    pub(crate) db_pool: DbConnectionPool,
    /// Root the authority hands to a session that has no project of its own.
    /// Derived from the database location, so it follows the runtime home
    /// rather than the operating system's temporary directory.
    temp_session_root: PathBuf,
    /// Directories a paired client may browse before it proposes a workspace
    /// root. Defaults to the runtime home, the only path the documented
    /// container deployment persists; deployments that mount repositories
    /// elsewhere widen it through `VIBEX_WORKSPACE_ROOTS`.
    browse_roots: Vec<PathBuf>,
    terminals: TerminalManager,
    worktrees: Option<Arc<dyn RemoteWorktreeSnapshotSource>>,
    worktree_lifecycle: Option<Arc<dyn RemoteWorktreeLifecycleSource>>,
    /// Project Port exports (`project_port.v1`), staged under
    /// `<runtime home>/snapshot-staging`.
    project_port: vibex_workspace_snapshot::SnapshotExports,
}

impl RemoteWorkbenchRuntime {
    pub fn new(db_path: impl Into<PathBuf>, terminals: TerminalManager) -> Self {
        let db_path = db_path.into();
        let db_pool = DbConnectionPool::new(&db_path);
        Self::with_pool(db_pool, terminals)
    }

    pub fn with_pool(db_pool: DbConnectionPool, terminals: TerminalManager) -> Self {
        let db_path = db_pool.db_path().to_path_buf();
        let temp_session_root = temporary_session_root_for_database(&db_path);
        let browse_roots = db_path
            .parent()
            .map(|home| vec![home.to_path_buf()])
            .unwrap_or_default();
        Self {
            project_port: vibex_workspace_snapshot::SnapshotExports::new(
                project_port::staging_root_for_database(&db_path),
            ),
            db_path,
            db_pool,
            temp_session_root,
            browse_roots,
            terminals,
            worktrees: None,
            worktree_lifecycle: None,
        }
    }

    pub fn database_pool(&self) -> &DbConnectionPool {
        &self.db_pool
    }

    /// Overrides where Project Port exports are staged. Deployments use
    /// `<runtime home>/snapshot-staging`; tests pin their own.
    pub fn with_project_port_staging_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.project_port = vibex_workspace_snapshot::SnapshotExports::new(root);
        self
    }

    pub(crate) fn project_port(&self) -> &vibex_workspace_snapshot::SnapshotExports {
        &self.project_port
    }

    /// Overrides where temporary session workspaces are created. Deployments
    /// use the location derived from the database; tests pin their own.
    pub fn with_temp_session_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.temp_session_root = root.into();
        self
    }

    pub fn temp_session_root(&self) -> &Path {
        &self.temp_session_root
    }

    /// Overrides the directories a paired client may browse. An empty list
    /// keeps the runtime home derived from the database.
    pub fn with_browse_roots(mut self, roots: Vec<PathBuf>) -> Self {
        if !roots.is_empty() {
            self.browse_roots = roots;
        }
        self
    }

    pub fn browse_roots(&self) -> &[PathBuf] {
        &self.browse_roots
    }

    pub fn with_worktree_snapshot_source(
        mut self,
        source: Arc<dyn RemoteWorktreeSnapshotSource>,
    ) -> Self {
        self.worktrees = Some(source);
        self
    }

    pub fn with_worktree_lifecycle_source(
        mut self,
        source: Arc<dyn RemoteWorktreeLifecycleSource>,
    ) -> Self {
        self.worktree_lifecycle = Some(source);
        self
    }
}

#[derive(Clone)]
pub struct RemoteProviderRuntime {
    db_pool: DbConnectionPool,
    /// The runtime-owned service carries profile-change listeners. When it is
    /// absent (legacy router builders and tests) a plain service is opened on
    /// the same database.
    service: Option<ProviderConfigService>,
}

impl RemoteProviderRuntime {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self::with_pool(DbConnectionPool::new(db_path))
    }

    pub fn with_pool(db_pool: DbConnectionPool) -> Self {
        Self {
            db_pool,
            service: None,
        }
    }

    pub fn with_config_service(mut self, service: ProviderConfigService) -> Self {
        self.db_pool = service.database_pool().clone();
        self.service = Some(service);
        self
    }

    fn service(&self) -> ProviderConfigService {
        self.service
            .clone()
            .unwrap_or_else(|| ProviderConfigService::with_pool(self.db_pool.clone()))
    }
}

impl RemoteRouterState {
    fn new(config: RemoteServiceConfig) -> Self {
        Self {
            config,
            capabilities: RemoteCapabilitySummary::foundation(),
            agent_manager: None,
            timeline_display_settings: None,
            composer_drafts: None,
            runtime_selection: None,
            runtime_lifecycle: None,
            message_submission: None,
            runtime_catalog: None,
            runtime_probes: None,
            agent_usage: None,
            mcp_app_bridge: None,
            agent_auth_contexts: None,
            scheduled_tasks: None,
            automation: None,
            agent_install: None,
            composer_commands: None,
            recovery: None,
            lan_pairing: None,
            pairing_publications: None,
            management_snapshot: None,
            sidebar_organization: None,
            team_service: None,
            bot_service: None,
            forge_service: None,
            browser_source: None,
            phone_source: None,
            computer_source: None,
            office_source: None,
            pdf_source: None,
            data_source: None,
            archive_source: None,
            media_source: None,
            plugin_home_dir: None,
            plugin_change_observer: None,
            workbench: None,
            provider: None,
            catalog: Arc::default(),
        }
    }

    fn with_agent_manager(config: RemoteServiceConfig, agent_manager: Arc<AgentManager>) -> Self {
        Self {
            config,
            capabilities: RemoteCapabilitySummary::with_agent_sessions(),
            agent_manager: Some(agent_manager),
            timeline_display_settings: None,
            composer_drafts: None,
            runtime_selection: None,
            runtime_lifecycle: None,
            message_submission: None,
            runtime_catalog: None,
            runtime_probes: None,
            agent_usage: None,
            mcp_app_bridge: None,
            agent_auth_contexts: None,
            scheduled_tasks: None,
            automation: None,
            agent_install: None,
            composer_commands: None,
            recovery: None,
            lan_pairing: None,
            pairing_publications: None,
            management_snapshot: None,
            sidebar_organization: None,
            team_service: None,
            bot_service: None,
            forge_service: None,
            browser_source: None,
            phone_source: None,
            computer_source: None,
            office_source: None,
            pdf_source: None,
            data_source: None,
            archive_source: None,
            media_source: None,
            plugin_home_dir: None,
            plugin_change_observer: None,
            workbench: None,
            provider: None,
            catalog: Arc::default(),
        }
    }

    fn with_agent_and_workbench(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
        workbench: RemoteWorkbenchRuntime,
    ) -> Self {
        let provider = RemoteProviderRuntime::with_pool(workbench.db_pool.clone());
        Self {
            config,
            capabilities: RemoteCapabilitySummary::with_agent_workbench_and_provider(),
            agent_manager: Some(agent_manager),
            timeline_display_settings: None,
            composer_drafts: None,
            runtime_selection: None,
            runtime_lifecycle: None,
            message_submission: None,
            runtime_catalog: None,
            runtime_probes: None,
            agent_usage: None,
            mcp_app_bridge: None,
            agent_auth_contexts: None,
            scheduled_tasks: None,
            automation: None,
            agent_install: None,
            composer_commands: None,
            recovery: None,
            lan_pairing: None,
            pairing_publications: None,
            management_snapshot: None,
            sidebar_organization: None,
            team_service: None,
            bot_service: None,
            forge_service: None,
            browser_source: None,
            phone_source: None,
            computer_source: None,
            office_source: None,
            pdf_source: None,
            data_source: None,
            archive_source: None,
            media_source: None,
            plugin_home_dir: None,
            plugin_change_observer: None,
            workbench: Some(workbench),
            provider: Some(provider),
            catalog: Arc::default(),
        }
    }

    fn with_agent_runtime_and_workbench(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
        runtime_selection: Arc<RuntimeSelectionService>,
        message_submission: Arc<MessageSubmissionCoordinator>,
        workbench: RemoteWorkbenchRuntime,
    ) -> Self {
        let provider = RemoteProviderRuntime::with_pool(workbench.db_pool.clone());
        Self {
            config,
            capabilities: RemoteCapabilitySummary::with_agent_workbench_and_provider(),
            agent_manager: Some(agent_manager),
            timeline_display_settings: None,
            composer_drafts: None,
            runtime_selection: Some(runtime_selection),
            runtime_lifecycle: None,
            message_submission: Some(message_submission),
            runtime_catalog: None,
            runtime_probes: None,
            agent_usage: None,
            mcp_app_bridge: None,
            agent_auth_contexts: None,
            scheduled_tasks: None,
            automation: None,
            agent_install: None,
            composer_commands: None,
            recovery: None,
            lan_pairing: None,
            pairing_publications: None,
            management_snapshot: None,
            sidebar_organization: None,
            team_service: None,
            bot_service: None,
            forge_service: None,
            browser_source: None,
            phone_source: None,
            computer_source: None,
            office_source: None,
            pdf_source: None,
            data_source: None,
            archive_source: None,
            media_source: None,
            plugin_home_dir: None,
            plugin_change_observer: None,
            workbench: Some(workbench),
            provider: Some(provider),
            catalog: Arc::default(),
        }
    }

    fn with_agent_runtime_lifecycle_and_workbench(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
        runtime_selection: Arc<RuntimeSelectionService>,
        runtime_lifecycle: Arc<RuntimeLifecycleService>,
        message_submission: Arc<MessageSubmissionCoordinator>,
        workbench: RemoteWorkbenchRuntime,
    ) -> Self {
        let mut state = Self::with_agent_runtime_and_workbench(
            config,
            agent_manager,
            runtime_selection,
            message_submission,
            workbench,
        );
        state.runtime_lifecycle = Some(runtime_lifecycle);
        state.capabilities.supports_runtime_lifecycle = true;
        state
    }

    fn health(&self) -> RemoteHealthStatus {
        RemoteHealthStatus {
            status: if self.config.enabled {
                RemoteHealthState::Ok
            } else {
                RemoteHealthState::Disabled
            },
            protocol_version: RemoteProtocolVersion::foundation(),
            service_name: self.config.service_name.clone(),
            checked_at_ms: unix_timestamp_ms(),
        }
    }

    fn info(&self) -> RemoteServiceInfo {
        RemoteServiceInfo {
            service_name: self.config.service_name.clone(),
            server_version: self.config.server_version.clone(),
            protocol_version: RemoteProtocolVersion::foundation(),
            capabilities: self.capabilities.clone(),
            remote_enabled: self.config.enabled,
            bind_addr: self.config.bind_addr.clone(),
            public_listener_enabled: self.config.public_listener_enabled(),
        }
    }
}

impl RemoteDispatcher {
    /// The catalogue revision log this dispatcher answers `ListSessionsSince`
    /// from. The gateway records into it and emits its `sidebar` events.
    pub(crate) fn catalog_log(&self) -> Arc<RemoteCatalogLog> {
        self.state.catalog.clone()
    }

    pub fn new(config: RemoteServiceConfig) -> Self {
        Self {
            state: RemoteRouterState::new(config),
        }
    }

    pub fn with_agent_manager(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
    ) -> Self {
        Self {
            state: RemoteRouterState::with_agent_manager(config, agent_manager),
        }
    }

    pub fn with_agent_and_workbench(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
        workbench: RemoteWorkbenchRuntime,
    ) -> Self {
        Self {
            state: RemoteRouterState::with_agent_and_workbench(config, agent_manager, workbench),
        }
    }

    pub fn with_agent_runtime_and_workbench(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
        runtime_selection: Arc<RuntimeSelectionService>,
        message_submission: Arc<MessageSubmissionCoordinator>,
        workbench: RemoteWorkbenchRuntime,
    ) -> Self {
        Self {
            state: RemoteRouterState::with_agent_runtime_and_workbench(
                config,
                agent_manager,
                runtime_selection,
                message_submission,
                workbench,
            ),
        }
    }

    pub fn with_agent_runtime_lifecycle_and_workbench(
        config: RemoteServiceConfig,
        agent_manager: Arc<AgentManager>,
        runtime_selection: Arc<RuntimeSelectionService>,
        runtime_lifecycle: Arc<RuntimeLifecycleService>,
        message_submission: Arc<MessageSubmissionCoordinator>,
        workbench: RemoteWorkbenchRuntime,
    ) -> Self {
        Self {
            state: RemoteRouterState::with_agent_runtime_lifecycle_and_workbench(
                config,
                agent_manager,
                runtime_selection,
                runtime_lifecycle,
                message_submission,
                workbench,
            ),
        }
    }

    /// Routes remote Provider management through the runtime's configured
    /// `ProviderConfigService`, so profile-change listeners observe remote
    /// mutations exactly like local ones.
    pub fn with_provider_config_service(mut self, service: ProviderConfigService) -> Self {
        if let Some(provider) = self.state.provider.as_mut() {
            provider.service = Some(service);
        }
        self
    }

    pub fn with_runtime_option_catalog_source(
        mut self,
        source: Arc<dyn RemoteRuntimeOptionCatalogSource>,
    ) -> Self {
        self.state.runtime_catalog = Some(source);
        self.state.capabilities.supports_seamless_runtime_selection =
            self.state.runtime_selection.is_some();
        self
    }

    pub fn with_timeline_display_settings_source(
        mut self,
        source: Arc<dyn RemoteAgentTimelineDisplaySettingsSource>,
    ) -> Self {
        self.state.timeline_display_settings = Some(source);
        self
    }

    pub fn with_composer_draft_source(
        mut self,
        source: Arc<dyn RemoteAgentComposerDraftSource>,
    ) -> Self {
        self.state.composer_drafts = Some(source);
        self
    }

    pub fn with_team_service(mut self, service: Arc<dyn RemoteTeamService>) -> Self {
        self.state.team_service = Some(service);
        self
    }

    pub fn supports_team(&self) -> bool {
        self.state.team_service.is_some()
    }

    pub fn with_bot_service(mut self, service: Arc<dyn RemoteBotService>) -> Self {
        self.state.bot_service = Some(service);
        self
    }

    pub fn supports_bots(&self) -> bool {
        self.state.bot_service.is_some()
    }

    pub fn with_forge_service(mut self, service: Arc<dyn RemoteForgeService>) -> Self {
        self.state.forge_service = Some(service);
        self
    }

    pub fn with_browser_source(mut self, source: Arc<dyn RemoteBrowserSource>) -> Self {
        self.state.browser_source = Some(source);
        self
    }

    pub fn has_browser_source(&self) -> bool {
        self.state.browser_source.is_some()
    }

    pub fn browser_source(&self) -> Option<&Arc<dyn RemoteBrowserSource>> {
        self.state.browser_source.as_ref()
    }

    pub fn with_phone_source(mut self, source: Arc<dyn RemotePhoneSource>) -> Self {
        self.state.phone_source = Some(source);
        self
    }

    pub fn has_phone_source(&self) -> bool {
        self.state.phone_source.is_some()
    }

    pub fn phone_source(&self) -> Option<&Arc<dyn RemotePhoneSource>> {
        self.state.phone_source.as_ref()
    }

    pub fn with_computer_source(mut self, source: Arc<dyn RemoteComputerSource>) -> Self {
        self.state.computer_source = Some(source);
        self
    }

    pub fn has_computer_source(&self) -> bool {
        self.state.computer_source.is_some()
    }

    pub fn computer_source(&self) -> Option<&Arc<dyn RemoteComputerSource>> {
        self.state.computer_source.as_ref()
    }

    pub fn with_office_source(mut self, source: Arc<dyn RemoteOfficeSource>) -> Self {
        self.state.office_source = Some(source);
        self
    }

    pub fn has_office_source(&self) -> bool {
        self.state.office_source.is_some()
    }

    pub fn office_source(&self) -> Option<&Arc<dyn RemoteOfficeSource>> {
        self.state.office_source.as_ref()
    }

    pub fn with_pdf_source(mut self, source: Arc<dyn RemotePdfSource>) -> Self {
        self.state.pdf_source = Some(source);
        self
    }

    pub fn has_pdf_source(&self) -> bool {
        self.state.pdf_source.is_some()
    }

    pub fn pdf_source(&self) -> Option<&Arc<dyn RemotePdfSource>> {
        self.state.pdf_source.as_ref()
    }

    pub fn with_data_source(mut self, source: Arc<dyn RemoteDataSource>) -> Self {
        self.state.data_source = Some(source);
        self
    }

    pub fn has_data_source(&self) -> bool {
        self.state.data_source.is_some()
    }

    pub fn data_source(&self) -> Option<&Arc<dyn RemoteDataSource>> {
        self.state.data_source.as_ref()
    }

    pub fn with_archive_source(mut self, source: Arc<dyn RemoteArchiveSource>) -> Self {
        self.state.archive_source = Some(source);
        self
    }

    pub fn has_archive_source(&self) -> bool {
        self.state.archive_source.is_some()
    }

    pub fn archive_source(&self) -> Option<&Arc<dyn RemoteArchiveSource>> {
        self.state.archive_source.as_ref()
    }

    pub fn with_media_source(mut self, source: Arc<dyn RemoteMediaSource>) -> Self {
        self.state.media_source = Some(source);
        self
    }

    pub fn has_media_source(&self) -> bool {
        self.state.media_source.is_some()
    }

    pub fn media_source(&self) -> Option<&Arc<dyn RemoteMediaSource>> {
        self.state.media_source.as_ref()
    }

    /// Sets the explicit runtime home directory used by remote plugin RPCs
    /// instead of inferring it from the database parent path.
    pub fn with_plugin_home_dir(mut self, home_dir: PathBuf) -> Self {
        self.state.plugin_home_dir = Some(home_dir);
        self
    }

    /// Registers an observer invoked after every successful mutating remote
    /// plugin RPC so the host runtime can sync local slots/themes and push
    /// invalidations to connected remote clients.
    pub fn with_plugin_change_observer(
        mut self,
        observer: Arc<dyn RemotePluginChangeObserver>,
    ) -> Self {
        self.state.plugin_change_observer = Some(observer);
        self
    }

    pub fn supports_forge(&self) -> bool {
        self.state.forge_service.is_some()
    }

    pub fn supports_timeline_display_settings(&self) -> bool {
        self.state.timeline_display_settings.is_some()
    }

    pub fn supports_composer_drafts(&self) -> bool {
        self.state.composer_drafts.is_some()
    }

    pub fn has_scheduled_task_source(&self) -> bool {
        self.state.scheduled_tasks.is_some()
    }

    pub fn has_worktree_lifecycle_source(&self) -> bool {
        self.state
            .workbench
            .as_ref()
            .is_some_and(|workbench| workbench.worktree_lifecycle.is_some())
    }

    pub fn has_automation_source(&self) -> bool {
        self.state.automation.is_some()
    }

    pub fn has_management_snapshot_source(&self) -> bool {
        self.state.management_snapshot.is_some()
    }

    pub fn has_recovery_source(&self) -> bool {
        self.state.recovery.is_some()
    }

    pub fn has_lan_pairing_source(&self) -> bool {
        self.state.lan_pairing.is_some()
    }

    pub fn lan_pairing_source(&self) -> Option<&Arc<dyn RemoteLanPairingSource>> {
        self.state.lan_pairing.as_ref()
    }

    pub fn with_lan_pairing_source(mut self, source: Arc<dyn RemoteLanPairingSource>) -> Self {
        self.state.lan_pairing = Some(source);
        self
    }

    /// Whether this runtime can say which ways it publishes itself.
    ///
    /// Deliberately independent of `has_lan_pairing_source`: the read is how a
    /// client learns there is nothing published, so a runtime that can pair
    /// nothing is exactly the one that has to answer it.
    pub fn has_pairing_route_source(&self) -> bool {
        self.state.pairing_publications.is_some()
    }

    pub fn pairing_route_source(&self) -> Option<&Arc<dyn RemotePairingRouteSource>> {
        self.state.pairing_publications.as_ref()
    }

    pub fn with_pairing_route_source(mut self, source: Arc<dyn RemotePairingRouteSource>) -> Self {
        self.state.pairing_publications = Some(source);
        self
    }

    pub fn has_composer_command_source(&self) -> bool {
        self.state.composer_commands.is_some()
    }

    pub fn with_composer_command_source(
        mut self,
        source: Arc<dyn RemoteAgentCommandDiscoverySource>,
    ) -> Self {
        self.state.composer_commands = Some(source);
        self
    }

    pub fn recovery_source(&self) -> Option<&Arc<dyn RemoteRecoverySource>> {
        self.state.recovery.as_ref()
    }

    pub fn with_recovery_source(mut self, source: Arc<dyn RemoteRecoverySource>) -> Self {
        self.state.recovery = Some(source);
        self
    }

    pub fn with_sidebar_organization_source(
        mut self,
        source: Arc<dyn RemoteSidebarOrganizationSource>,
    ) -> Self {
        self.state.sidebar_organization = Some(source);
        self
    }

    pub fn with_agent_runtime_probe_source(
        mut self,
        source: Arc<dyn RemoteAgentRuntimeProbeSource>,
    ) -> Self {
        self.state.runtime_probes = Some(source);
        self
    }

    pub fn with_agent_usage_source(mut self, source: Arc<dyn RemoteAgentUsageSource>) -> Self {
        self.state.agent_usage = Some(source);
        self
    }

    pub fn with_mcp_app_bridge_source(mut self, source: Arc<dyn RemoteMcpAppBridgeSource>) -> Self {
        self.state.mcp_app_bridge = Some(source);
        self
    }

    pub fn with_agent_auth_context_source(
        mut self,
        source: Arc<dyn RemoteAgentAuthContextSource>,
    ) -> Self {
        self.state.agent_auth_contexts = Some(source);
        self.state.capabilities.supports_agent_account_auth = true;
        self
    }

    pub fn with_scheduled_task_source(
        mut self,
        source: Arc<dyn RemoteScheduledTaskSource>,
    ) -> Self {
        self.state.scheduled_tasks = Some(source);
        self.state.capabilities.supports_scheduled_tasks = true;
        self
    }

    pub fn with_automation_source(mut self, source: Arc<dyn RemoteAutomationSource>) -> Self {
        self.state.automation = Some(source);
        self.state.capabilities.supports_automation = true;
        self
    }

    pub fn with_agent_install_source(mut self, source: Arc<dyn RemoteAgentInstallSource>) -> Self {
        self.state.agent_install = Some(source);
        self
    }

    pub fn with_management_snapshot_source(
        mut self,
        source: Arc<dyn RemoteManagementSnapshotSource>,
    ) -> Self {
        self.state.management_snapshot = Some(source);
        self.state.capabilities.supports_management_snapshot = true;
        self
    }

    pub fn health(&self) -> RemoteHealthStatus {
        self.state.health()
    }

    pub fn info(&self) -> RemoteServiceInfo {
        self.state.info()
    }

    pub async fn dispatch(&self, request: RemoteRequestEnvelope) -> RemoteResponseEnvelope {
        Box::pin(handle_request(&self.state, request)).await
    }
}

pub fn build_router(config: RemoteServiceConfig) -> RemoteRouter {
    let dispatcher = RemoteDispatcher::new(config);
    build_router_with_dispatcher(dispatcher)
}

pub fn build_router_with_dispatcher(dispatcher: RemoteDispatcher) -> RemoteRouter {
    Router::new()
        .route("/health", get(health))
        .route("/api/info", get(info))
        .route("/api/agent", post(agent))
        .route("/api/workbench", post(workbench))
        .route("/api/provider", post(provider))
        .route("/ws", get(ws))
        .with_state(dispatcher)
}

pub fn build_router_with_agent(
    config: RemoteServiceConfig,
    agent_manager: Arc<AgentManager>,
) -> RemoteRouter {
    let dispatcher = RemoteDispatcher::with_agent_manager(config, agent_manager);
    build_router_with_dispatcher(dispatcher)
}

pub fn build_router_with_agent_and_workbench(
    config: RemoteServiceConfig,
    agent_manager: Arc<AgentManager>,
    workbench_runtime: RemoteWorkbenchRuntime,
) -> RemoteRouter {
    let dispatcher =
        RemoteDispatcher::with_agent_and_workbench(config, agent_manager, workbench_runtime);
    build_router_with_dispatcher(dispatcher)
}

pub fn build_router_with_agent_runtime_lifecycle_and_workbench(
    config: RemoteServiceConfig,
    agent_manager: Arc<AgentManager>,
    runtime_selection: Arc<RuntimeSelectionService>,
    runtime_lifecycle: Arc<RuntimeLifecycleService>,
    message_submission: Arc<MessageSubmissionCoordinator>,
    workbench_runtime: RemoteWorkbenchRuntime,
) -> RemoteRouter {
    let dispatcher = RemoteDispatcher::with_agent_runtime_lifecycle_and_workbench(
        config,
        agent_manager,
        runtime_selection,
        runtime_lifecycle,
        message_submission,
        workbench_runtime,
    );
    build_router_with_dispatcher(dispatcher)
}

pub fn build_default_disabled_router() -> RemoteRouter {
    build_router(RemoteServiceConfig::loopback_disabled())
}

pub struct RemoteTrustService;

impl RemoteTrustService {
    pub const DEFAULT_PAIRING_TTL_MS: u32 = 5 * 60 * 1000;
    pub const MAX_PAIRING_TTL_MS: u32 = 30 * 60 * 1000;

    pub fn create_pairing_code(
        conn: &DbConnection,
        request: RemoteCreatePairingCodeRequest,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        Self::create_pairing_code_with_role(conn, request, RemoteDeviceRole::Client)
    }

    /// Mints a one-time code that pairs a compute worker, and nothing else.
    ///
    /// This is the only path that creates a worker code: the role is written
    /// to the pairing record here and the claim never supplies it. The device
    /// it produces holds no action class, so the permission level stored with
    /// it is the least one and has no effect.
    pub fn create_compute_worker_pairing_code(
        conn: &DbConnection,
        ttl_ms: Option<u32>,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        Self::create_pairing_code_with_role(
            conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::ReadOnly,
                ttl_ms,
            },
            RemoteDeviceRole::ComputeWorker,
        )
    }

    /// Mints a pairing code scoped to `RemoteDeviceRole::PeerInstance` so
    /// another Vibex runtime can pair for cross-instance Bot collaboration and
    /// worker orchestration without gaining device/provider admin powers.
    pub fn create_peer_instance_pairing_code(
        conn: &DbConnection,
        permission_level: RemoteDevicePermissionLevel,
        ttl_ms: Option<u32>,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        Self::create_pairing_code_with_role(
            conn,
            RemoteCreatePairingCodeRequest {
                permission_level,
                ttl_ms,
            },
            RemoteDeviceRole::PeerInstance,
        )
    }

    /// Mints a colleague Bot-only pairing code scoped strictly to
    /// `(RemoteDeviceRole::PeerInstance, RemoteDevicePermissionLevel::PeerBotOnly)`.
    ///
    /// Colleague peers paired through this path receive only `PeerBotCollaborate`
    /// and tenant-filtered `bot_events.v1` — zero project, file, Git, terminal,
    /// provider, or local session reads.
    pub fn create_colleague_peer_pairing_code(
        conn: &DbConnection,
        ttl_ms: Option<u32>,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        Self::create_peer_instance_pairing_code(
            conn,
            RemoteDevicePermissionLevel::PeerBotOnly,
            ttl_ms,
        )
    }

    fn create_pairing_code_with_role(
        conn: &DbConnection,
        request: RemoteCreatePairingCodeRequest,
        device_role: RemoteDeviceRole,
    ) -> VibexResult<RemoteCreatePairingCodeResponse> {
        let now = unix_timestamp_ms();
        let ttl_ms = request
            .ttl_ms
            .unwrap_or(Self::DEFAULT_PAIRING_TTL_MS)
            .clamp(1, Self::MAX_PAIRING_TTL_MS);
        // Pairing codes are entered manually on a second device.  Use a
        // bounded, grouped numeric code while retaining the full entropy of a
        // UUID-derived value; only its hash is persisted.
        let pairing_code = generate_pairing_code();
        let pairing = RemotePairingCode {
            pairing_id: RequestId::new(),
            permission_level: request.permission_level,
            expires_at_ms: now + i64::from(ttl_ms),
            claimed_device_id: None,
            created_at_ms: now,
            claimed_at_ms: None,
        };

        RemotePairingCodeRepository::insert(
            conn,
            &RemotePairingCodeRecord {
                pairing: pairing.clone(),
                code_hash: hash_secret(&pairing_code),
                device_role,
            },
        )?;
        Self::insert_audit(
            conn,
            None,
            RemoteAuditAction::PairingCodeCreated,
            RemoteAuditTargetKind::PairingCode,
            Some(pairing.pairing_id.as_str().to_string()),
            RemoteAuditOutcome::Created,
            match device_role {
                RemoteDeviceRole::Client => format!(
                    "Pairing code created for {:?} device permission",
                    request.permission_level
                ),
                _ => format!(
                    "Pairing code created for a {} device",
                    device_role.wire_name()
                ),
            },
            None,
            None,
        )?;

        Ok(RemoteCreatePairingCodeResponse {
            pairing,
            pairing_code,
        })
    }

    /// The device record a completed pairing writes.
    ///
    /// A client presents one long-lived identity key for its whole lifetime,
    /// so a phone that pairs again is the same client rather than a new one:
    /// its existing row keeps its id and creation time, and the fresh pairing
    /// replaces the grant it holds. Reusing the row keeps the trust store at
    /// one entry per client and keeps every audit record attached to it. A
    /// client that presents a new identity — a reinstall, or a client that
    /// never sent one — still gets its own row.
    ///
    /// A row is only reused for a pairing of the role it was created with. An
    /// identity key already held by a device of another role fails
    /// `remote_pairing_role_mismatch` before anything is written: presenting
    /// a client's key to a worker code (or a worker's key to a client code or
    /// offer) must neither flip that row's role in place nor take over its
    /// device id.
    fn paired_device(
        conn: &DbConnection,
        public_key: Option<&str>,
        display_name: &str,
        permission_level: RemoteDevicePermissionLevel,
        device_role: RemoteDeviceRole,
        now: i64,
    ) -> VibexResult<RemoteDeviceDetail> {
        let existing = public_key
            .map(|key| RemoteDeviceRepository::find_by_public_key(conn, key))
            .transpose()?
            .flatten();
        if existing
            .as_ref()
            .is_some_and(|record| record.device_role != device_role)
        {
            return Err(pairing_role_mismatch());
        }
        Ok(RemoteDeviceDetail {
            device_id: existing
                .as_ref()
                .map_or_else(DeviceId::new, |record| record.detail.device_id.clone()),
            display_name: display_name.to_string(),
            public_key: public_key.map(str::to_string),
            // Replacing a grant must invalidate anything cached against the
            // old one, the same way a permission change does.
            grant_revision: existing
                .as_ref()
                .map_or(1, |record| record.detail.grant_revision.saturating_add(1)),
            permission_level,
            status: RemoteDeviceStatus::Active,
            paired_at_ms: Some(now),
            last_seen_at_ms: Some(now),
            revoked_at_ms: None,
            created_at_ms: existing
                .as_ref()
                .map_or(now, |record| record.detail.created_at_ms),
            updated_at_ms: now,
        })
    }

    /// Claims a pairing code on behalf of a phone, desktop, or terminal
    /// client. A compute-worker code is refused here without being consumed.
    pub fn claim_pairing_code(
        conn: &DbConnection,
        request: RemoteClaimPairingCodeRequest,
    ) -> VibexResult<RemoteClaimPairingCodeResponse> {
        Self::claim_pairing_code_as(conn, request, RemoteDeviceRole::Client)
    }

    /// Claims a pairing code on behalf of a compute worker. Only a code minted
    /// by [`Self::create_compute_worker_pairing_code`] is accepted; a client
    /// code is refused here without being consumed.
    ///
    /// The claimant's kind comes from which entry point it called, never from
    /// the claim body, and the device's role comes from the pairing record.
    pub fn claim_compute_worker_pairing_code(
        conn: &DbConnection,
        request: RemoteClaimPairingCodeRequest,
    ) -> VibexResult<RemoteClaimPairingCodeResponse> {
        Self::claim_pairing_code_as(conn, request, RemoteDeviceRole::ComputeWorker)
    }

    /// Claims a pairing code minted for a federated peer Vibex runtime.
    pub fn claim_peer_instance_pairing_code(
        conn: &DbConnection,
        request: RemoteClaimPairingCodeRequest,
    ) -> VibexResult<RemoteClaimPairingCodeResponse> {
        Self::claim_pairing_code_as(conn, request, RemoteDeviceRole::PeerInstance)
    }

    fn claim_pairing_code_as(
        conn: &DbConnection,
        request: RemoteClaimPairingCodeRequest,
        claimant: RemoteDeviceRole,
    ) -> VibexResult<RemoteClaimPairingCodeResponse> {
        if request.display_name.trim().is_empty() {
            return Err(remote_error(
                "remote_device_display_name_required",
                "remote device display name is required",
            ));
        }

        let pairing_code = canonical_pairing_code(&request.pairing_code).ok_or_else(|| {
            remote_error("remote_pairing_code_invalid", "pairing code is invalid")
        })?;
        let code_hash = hash_secret(&pairing_code);
        let Some(pairing_record) = RemotePairingCodeRepository::get_by_hash(conn, &code_hash)?
        else {
            Self::insert_audit(
                conn,
                None,
                RemoteAuditAction::PairingCodeRejected,
                RemoteAuditTargetKind::PairingCode,
                None,
                RemoteAuditOutcome::Denied,
                "Pairing claim rejected with invalid code",
                None,
                None,
            )?;
            return Err(remote_error(
                "remote_pairing_code_invalid",
                "pairing code is invalid",
            ));
        };

        if pairing_record.pairing.claimed_at_ms.is_some() {
            Self::insert_audit(
                conn,
                pairing_record.pairing.claimed_device_id.clone(),
                RemoteAuditAction::PairingCodeRejected,
                RemoteAuditTargetKind::PairingCode,
                Some(pairing_record.pairing.pairing_id.as_str().to_string()),
                RemoteAuditOutcome::Denied,
                "Pairing claim rejected because the code was already claimed",
                None,
                None,
            )?;
            return Err(remote_error(
                "remote_pairing_code_invalid",
                "pairing code has already been claimed",
            ));
        }

        let now = unix_timestamp_ms();
        if pairing_record.pairing.expires_at_ms <= now {
            Self::insert_audit(
                conn,
                None,
                RemoteAuditAction::PairingCodeRejected,
                RemoteAuditTargetKind::PairingCode,
                Some(pairing_record.pairing.pairing_id.as_str().to_string()),
                RemoteAuditOutcome::Denied,
                "Pairing claim rejected because the code expired",
                None,
                None,
            )?;
            return Err(remote_error(
                "remote_pairing_code_expired",
                "pairing code has expired",
            ));
        }

        // Checked before anything is written, so a code presented to the wrong
        // entry point stays claimable by the kind of device it was minted for.
        if pairing_record.device_role != claimant {
            Self::insert_audit(
                conn,
                None,
                RemoteAuditAction::PairingCodeRejected,
                RemoteAuditTargetKind::PairingCode,
                Some(pairing_record.pairing.pairing_id.as_str().to_string()),
                RemoteAuditOutcome::Denied,
                format!(
                    "Pairing claim rejected: a {} code was presented by a {} device",
                    pairing_record.device_role.wire_name(),
                    claimant.wire_name()
                ),
                None,
                None,
            )?;
            return Err(pairing_role_mismatch());
        }

        let auth_token = generate_secret("auth");
        let device = match Self::paired_device(
            conn,
            request.public_key.as_deref(),
            request.display_name.trim(),
            pairing_record.pairing.permission_level,
            pairing_record.device_role,
            now,
        ) {
            Ok(device) => device,
            Err(error) => {
                if error.code == "remote_pairing_role_mismatch" {
                    Self::insert_audit(
                        conn,
                        None,
                        RemoteAuditAction::PairingCodeRejected,
                        RemoteAuditTargetKind::PairingCode,
                        Some(pairing_record.pairing.pairing_id.as_str().to_string()),
                        RemoteAuditOutcome::Denied,
                        format!(
                            "Pairing claim rejected: the identity key belongs to a device \
                             that is not a {}",
                            pairing_record.device_role.wire_name()
                        ),
                        None,
                        None,
                    )?;
                }
                return Err(error);
            }
        };
        let transaction = conn.unchecked_transaction().map_err(|_| {
            VibexError::storage(
                "remote_pairing_transaction_failed",
                "failed to start remote pairing transaction",
            )
        })?;
        RemoteDeviceRepository::upsert(
            &transaction,
            &RemoteDeviceRecord {
                detail: device.clone(),
                auth_secret_hash: hash_secret(&auth_token),
                device_role: pairing_record.device_role,
            },
        )?;
        RemotePairingCodeRepository::mark_claimed(
            &transaction,
            &pairing_record.pairing.pairing_id,
            &device.device_id,
            now,
        )?;
        Self::insert_audit(
            &transaction,
            Some(device.device_id.clone()),
            RemoteAuditAction::PairingCodeClaimed,
            RemoteAuditTargetKind::Device,
            Some(device.device_id.as_str().to_string()),
            RemoteAuditOutcome::Allowed,
            format!("Device '{}' paired successfully", device.display_name),
            None,
            None,
        )?;
        transaction.commit().map_err(|_| {
            VibexError::storage(
                "remote_pairing_commit_failed",
                "failed to commit remote pairing claim",
            )
        })?;
        // A claim that reuses a row replaces its grant: connections that
        // authenticated with the old one must stop answering for it.
        connection_auth::invalidate_device(&device.device_id);

        Ok(RemoteClaimPairingCodeResponse { device, auth_token })
    }

    pub fn authenticate(
        conn: &DbConnection,
        proof: RemoteAuthProof,
    ) -> VibexResult<RemoteAuthContext> {
        let Some(device) = RemoteDeviceRepository::get(conn, &proof.device_id)? else {
            return Err(remote_error(
                "remote_device_unknown",
                "remote device is unknown",
            ));
        };

        if device.detail.status == RemoteDeviceStatus::Revoked {
            Self::audit_auth_failure(conn, Some(device.detail.device_id.clone()), "revoked")?;
            return Err(remote_error(
                "remote_device_revoked",
                "remote device is revoked",
            ));
        }

        if device.auth_secret_hash != hash_secret(&proof.auth_token) {
            Self::audit_auth_failure(conn, Some(device.detail.device_id.clone()), "invalid token")?;
            return Err(remote_error(
                "remote_auth_invalid",
                "remote authentication failed",
            ));
        }

        let now = unix_timestamp_ms();
        RemoteDeviceRepository::update_last_seen(conn, &device.detail.device_id, now)?;
        Self::insert_audit(
            conn,
            Some(device.detail.device_id.clone()),
            RemoteAuditAction::DeviceAuthenticated,
            RemoteAuditTargetKind::Device,
            Some(device.detail.device_id.as_str().to_string()),
            RemoteAuditOutcome::Allowed,
            format!("Device '{}' authenticated", device.detail.display_name),
            None,
            None,
        )?;

        Ok(RemoteAuthContext {
            device_id: device.detail.device_id,
            display_name: device.detail.display_name,
            permission_level: device.detail.permission_level,
            device_role: device.device_role,
            authenticated_at_ms: now,
        })
    }

    /// Verifies an already-authenticated session's proof without appending a
    /// new `DeviceAuthenticated` audit log row on every frame or heartbeat.
    /// Revoked devices and invalid tokens are still rejected and audited.
    pub fn verify_active_proof(
        conn: &DbConnection,
        proof: &RemoteAuthProof,
    ) -> VibexResult<RemoteAuthContext> {
        let Some(device) = RemoteDeviceRepository::get(conn, &proof.device_id)? else {
            return Err(remote_error(
                "remote_device_unknown",
                "remote device is unknown",
            ));
        };

        if device.detail.status == RemoteDeviceStatus::Revoked {
            Self::audit_auth_failure(conn, Some(device.detail.device_id.clone()), "revoked")?;
            return Err(remote_error(
                "remote_device_revoked",
                "remote device is revoked",
            ));
        }

        if device.auth_secret_hash != hash_secret(&proof.auth_token) {
            Self::audit_auth_failure(conn, Some(device.detail.device_id.clone()), "invalid token")?;
            return Err(remote_error(
                "remote_auth_invalid",
                "remote authentication failed",
            ));
        }

        Ok(RemoteAuthContext {
            device_id: device.detail.device_id,
            display_name: device.detail.display_name,
            permission_level: device.detail.permission_level,
            device_role: device.device_role,
            authenticated_at_ms: unix_timestamp_ms(),
        })
    }

    pub fn revoke_device(
        conn: &DbConnection,
        request: RemoteRevokeDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        if RemoteDeviceRepository::get(conn, &request.device_id)?.is_none() {
            return Err(remote_error(
                "remote_device_unknown",
                "remote device is unknown",
            ));
        }

        let revoked =
            RemoteDeviceRepository::revoke(conn, &request.device_id, unix_timestamp_ms())?;
        let reason = request
            .reason
            .as_deref()
            .map(audit_summary)
            .unwrap_or_else(|| "No reason provided".to_string());
        Self::insert_audit(
            conn,
            Some(revoked.detail.device_id.clone()),
            RemoteAuditAction::DeviceRevoked,
            RemoteAuditTargetKind::Device,
            Some(revoked.detail.device_id.as_str().to_string()),
            RemoteAuditOutcome::Revoked,
            format!("Device '{}' revoked: {reason}", revoked.detail.display_name),
            None,
            None,
        )?;
        connection_auth::invalidate_device(&revoked.detail.device_id);
        Ok(revoked.detail)
    }

    /// Removes one trust-store record, revoking its grant when it is still
    /// active.
    ///
    /// The record is what the desktop remembers about a client, so deleting an
    /// active one would silently drop a live grant. The revoke therefore runs
    /// first and in the same transaction, and the caller disconnects any live
    /// connection. Audit rows are never deleted; they keep their history with
    /// the device link cleared.
    pub fn delete_device(
        conn: &DbConnection,
        request: RemoteDeleteDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let Some(record) = RemoteDeviceRepository::get(conn, &request.device_id)? else {
            return Err(remote_error(
                "remote_device_unknown",
                "remote device is unknown",
            ));
        };
        let reason = request
            .reason
            .as_deref()
            .map(audit_summary)
            .unwrap_or_else(|| "No reason provided".to_string());
        let now = unix_timestamp_ms();
        let transaction = conn.unchecked_transaction().map_err(|_| {
            VibexError::storage(
                "remote_device_delete_transaction_failed",
                "failed to start remote device delete transaction",
            )
        })?;
        if record.detail.status == RemoteDeviceStatus::Active {
            RemoteDeviceRepository::revoke(&transaction, &request.device_id, now)?;
            Self::insert_audit(
                &transaction,
                None,
                RemoteAuditAction::DeviceRevoked,
                RemoteAuditTargetKind::Device,
                Some(request.device_id.as_str().to_string()),
                RemoteAuditOutcome::Revoked,
                format!(
                    "Device '{}' revoked before its record was deleted: {reason}",
                    record.detail.display_name
                ),
                None,
                None,
            )?;
        }
        RemoteDeviceRepository::delete(&transaction, &request.device_id)?;
        Self::insert_audit(
            &transaction,
            None,
            RemoteAuditAction::DeviceDeleted,
            RemoteAuditTargetKind::Device,
            Some(request.device_id.as_str().to_string()),
            RemoteAuditOutcome::Revoked,
            format!(
                "Device '{}' record deleted: {reason}",
                record.detail.display_name
            ),
            None,
            None,
        )?;
        transaction.commit().map_err(|_| {
            VibexError::storage(
                "remote_device_delete_commit_failed",
                "failed to commit remote device delete",
            )
        })?;
        connection_auth::invalidate_device(&request.device_id);
        Ok(record.detail)
    }

    /// Returns a revoked device to service.
    ///
    /// The grant it was paired with is kept, so a client that still holds that
    /// credential reconnects without pairing again — which is exactly what an
    /// operator restoring a device expects. Only a revoked record can be
    /// restored: an active one is already in service, and restoring it would
    /// silently move its grant revision.
    pub fn restore_device(
        conn: &DbConnection,
        request: RemoteRestoreDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let Some(record) = RemoteDeviceRepository::get(conn, &request.device_id)? else {
            return Err(remote_error(
                "remote_device_unknown",
                "remote device is unknown",
            ));
        };
        if record.detail.status != RemoteDeviceStatus::Revoked {
            return Err(remote_error(
                "remote_device_not_revoked",
                "remote device access is not revoked",
            ));
        }
        let reason = request
            .reason
            .as_deref()
            .map(audit_summary)
            .unwrap_or_else(|| "No reason provided".to_string());
        let now = unix_timestamp_ms();
        let transaction = conn.unchecked_transaction().map_err(|_| {
            VibexError::storage(
                "remote_device_restore_transaction_failed",
                "failed to start remote device restore transaction",
            )
        })?;
        let restored = RemoteDeviceRepository::restore(&transaction, &request.device_id, now)?;
        Self::insert_audit(
            &transaction,
            Some(restored.detail.device_id.clone()),
            RemoteAuditAction::DeviceRestored,
            RemoteAuditTargetKind::Device,
            Some(restored.detail.device_id.as_str().to_string()),
            RemoteAuditOutcome::Allowed,
            format!(
                "Device '{}' access restored: {reason}",
                restored.detail.display_name
            ),
            None,
            None,
        )?;
        transaction.commit().map_err(|_| {
            VibexError::storage(
                "remote_device_restore_commit_failed",
                "failed to commit remote device restore",
            )
        })?;
        connection_auth::invalidate_device(&restored.detail.device_id);
        Ok(restored.detail)
    }

    /// Renames one paired device in the trust store.
    ///
    /// The name is what the device list and the device's own "name on this
    /// runtime" surface show, so the runtime stays the single authority for it.
    /// The grant, status, and revision are untouched; the rename is audited.
    pub fn rename_device(
        conn: &DbConnection,
        request: RemoteRenameDeviceRequest,
    ) -> VibexResult<RemoteDeviceDetail> {
        let display_name = normalized_display_name(&request.display_name)?;
        let Some(record) = RemoteDeviceRepository::get(conn, &request.device_id)? else {
            return Err(remote_error(
                "remote_device_unknown",
                "remote device is unknown",
            ));
        };
        let previous_name = record.detail.display_name.clone();
        if previous_name == display_name {
            return Ok(record.detail);
        }
        let renamed = RemoteDeviceRepository::rename(
            conn,
            &request.device_id,
            &display_name,
            unix_timestamp_ms(),
        )?;
        Self::insert_audit(
            conn,
            Some(renamed.detail.device_id.clone()),
            RemoteAuditAction::DeviceRenamed,
            RemoteAuditTargetKind::Device,
            Some(renamed.detail.device_id.as_str().to_string()),
            RemoteAuditOutcome::Allowed,
            format!("Device renamed from '{previous_name}' to '{display_name}'"),
            None,
            None,
        )?;
        // The grant is untouched, so open connections stay; the bump only
        // makes them pick up the name their audit rows carry.
        connection_auth::invalidate_device(&renamed.detail.device_id);
        Ok(renamed.detail)
    }

    /// Renames the runtime itself.
    ///
    /// Every client renders the published name from its handshake, so storing
    /// it here is what makes one rename visible to all of them. The name is
    /// audited like any other device-management mutation.
    pub fn rename_runtime(conn: &DbConnection, display_name: &str) -> VibexResult<String> {
        let display_name = normalized_display_name(display_name)?;
        RuntimeIdentityRepository::set_display_name(conn, &display_name, unix_timestamp_ms())?;
        Self::insert_audit(
            conn,
            None,
            RemoteAuditAction::RuntimeRenamed,
            RemoteAuditTargetKind::System,
            Some("runtime".to_string()),
            RemoteAuditOutcome::Allowed,
            format!("Runtime renamed to '{display_name}'"),
            None,
            None,
        )?;
        Ok(display_name)
    }

    /// The runtime's published name, falling back to the name the deployment
    /// configured when no operator has renamed it.
    pub fn runtime_display_name(conn: &DbConnection, fallback: &str) -> VibexResult<String> {
        if let Some(stored) = RuntimeIdentityRepository::display_name(conn)? {
            return Ok(stored);
        }
        Ok(normalized_display_name(fallback).unwrap_or_else(|_| fallback.trim().to_string()))
    }

    pub fn authorize_action(
        conn: &DbConnection,
        auth: &RemoteAuthContext,
        action: RemoteActionClass,
        request_id: Option<RequestId>,
        correlation_id: Option<vibex_core::CorrelationId>,
    ) -> VibexResult<()> {
        let allowed = Self::action_allowed(auth, action);
        Self::audit_authorization(conn, auth, action, allowed, request_id, correlation_id)?;
        if allowed {
            Ok(())
        } else {
            Err(Self::permission_denied())
        }
    }

    /// Authenticates and authorizes one remote request.
    ///
    /// When the request runs inside an RPC of a Remote v2 connection and
    /// `proof` is that connection's own credential, the connection's context
    /// answers: the grant is confirmed against the store without writing,
    /// `last_seen` is throttled, and an allowed read on a read-only RPC is
    /// counted toward an aggregated audit row. Every other request — and every
    /// mutation, denial, and authentication failure — is audited per call.
    pub(crate) fn authorize_request(
        conn: &DbConnection,
        proof: RemoteAuthProof,
        action: RemoteActionClass,
        request_id: Option<RequestId>,
        correlation_id: Option<vibex_core::CorrelationId>,
    ) -> VibexResult<RemoteAuthContext> {
        if let Some(scope) = connection_auth::scope_for(&proof) {
            return scope
                .auth
                .authorize(conn, action, scope.read_only, request_id, correlation_id);
        }
        let auth = Self::authenticate(conn, proof)?;
        Self::authorize_action(conn, &auth, action, request_id, correlation_id)?;
        Ok(auth)
    }

    /// Authenticates one remote request that is not itself an authorization
    /// decision, through the connection's context when it has one.
    pub(crate) fn authenticate_request(
        conn: &DbConnection,
        proof: RemoteAuthProof,
    ) -> VibexResult<RemoteAuthContext> {
        match connection_auth::scope_for(&proof) {
            Some(scope) => scope.auth.authenticate(conn),
            None => Self::authenticate(conn, proof),
        }
    }

    /// Whether `auth` may perform `action`. `Client` follows its permission
    /// level, `PeerInstance` holds only its scoped peer-federation subset, and
    /// `ComputeWorker`/`Unknown` hold none.
    fn action_allowed(auth: &RemoteAuthContext, action: RemoteActionClass) -> bool {
        vibex_core::remote_device_action_allowed(auth.device_role, auth.permission_level, action)
    }

    fn permission_denied() -> VibexError {
        VibexError::new(
            ErrorCategory::Permission,
            "remote_permission_denied",
            "remote device permission level does not allow this action",
        )
    }

    /// The per-call audit row of one authorization decision.
    fn audit_authorization(
        conn: &DbConnection,
        auth: &RemoteAuthContext,
        action: RemoteActionClass,
        allowed: bool,
        request_id: Option<RequestId>,
        correlation_id: Option<vibex_core::CorrelationId>,
    ) -> VibexResult<()> {
        Self::insert_audit(
            conn,
            Some(auth.device_id.clone()),
            if allowed {
                RemoteAuditAction::PermissionAllowed
            } else {
                RemoteAuditAction::PermissionDenied
            },
            audit_target_for_action(action),
            Some(format!("{action:?}")),
            if allowed {
                RemoteAuditOutcome::Allowed
            } else {
                RemoteAuditOutcome::Denied
            },
            format!(
                "Device '{}' requested {:?}: {}",
                auth.display_name,
                action,
                if allowed { "allowed" } else { "denied" }
            ),
            request_id,
            correlation_id,
        )
    }

    fn audit_auth_failure(
        conn: &DbConnection,
        device_id: Option<DeviceId>,
        reason: &str,
    ) -> VibexResult<()> {
        Self::insert_audit(
            conn,
            device_id,
            RemoteAuditAction::DeviceAuthFailed,
            RemoteAuditTargetKind::Device,
            None,
            RemoteAuditOutcome::Denied,
            format!("Remote authentication failed: {}", audit_summary(reason)),
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_audit(
        conn: &DbConnection,
        device_id: Option<DeviceId>,
        action: RemoteAuditAction,
        target_kind: RemoteAuditTargetKind,
        target_id: Option<String>,
        outcome: RemoteAuditOutcome,
        redacted_summary: impl Into<String>,
        request_id: Option<RequestId>,
        correlation_id: Option<vibex_core::CorrelationId>,
    ) -> VibexResult<()> {
        RemoteAuditRepository::insert(
            conn,
            &RemoteAuditRecord {
                audit_id: RequestId::new(),
                device_id,
                action,
                target_kind,
                target_id,
                outcome,
                redacted_summary: audit_summary(&redacted_summary.into()),
                request_id,
                correlation_id,
                created_at_ms: unix_timestamp_ms(),
                event_count: 1,
            },
        )
    }
}

/// The error a pairing claim gets when the code was minted for another kind
/// of device. It names no role so a probe learns nothing about the code.
pub(crate) fn pairing_role_mismatch() -> VibexError {
    VibexError::new(
        ErrorCategory::Permission,
        "remote_pairing_role_mismatch",
        "this pairing code is for a different kind of device",
    )
}

fn generate_secret(prefix: &str) -> String {
    format!("{prefix}-{}", RequestId::new().into_string())
}

fn generate_pairing_code() -> String {
    let digest = Sha256::digest(RequestId::new().as_str().as_bytes());
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let value = u64::from_be_bytes(bytes) % 1_000_000_000;
    let digits = format!("{value:09}");
    format!("{}-{}-{}", &digits[..3], &digits[3..6], &digits[6..])
}

fn canonical_pairing_code(value: &str) -> Option<String> {
    let digits = value
        .chars()
        .filter(|character| character.is_ascii_digit())
        .collect::<String>();
    if digits.len() != 9
        || !value
            .chars()
            .all(|character| character.is_ascii_digit() || matches!(character, '-' | ' ' | '\t'))
    {
        return None;
    }
    Some(format!(
        "{}-{}-{}",
        &digits[..3],
        &digits[3..6],
        &digits[6..]
    ))
}

fn hash_secret(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        encoded.push_str(&format!("{byte:02x}"));
    }
    format!("sha256:{encoded}")
}

#[cfg(test)]
fn permission_allows(permission: RemoteDevicePermissionLevel, action: RemoteActionClass) -> bool {
    vibex_core::remote_device_action_allowed(RemoteDeviceRole::Client, permission, action)
}

fn audit_target_for_action(action: RemoteActionClass) -> RemoteAuditTargetKind {
    match action {
        RemoteActionClass::ReadProject => RemoteAuditTargetKind::System,
        RemoteActionClass::ReadAgentSession
        | RemoteActionClass::MutateAgentSession
        | RemoteActionClass::PeerBotCollaborate
        | RemoteActionClass::PeerDelegation => RemoteAuditTargetKind::AgentSession,
        RemoteActionClass::MutateAgentAuthentication => RemoteAuditTargetKind::AgentAuthentication,
        RemoteActionClass::ResolvePermission => RemoteAuditTargetKind::Permission,
        RemoteActionClass::ResolveElicitation => RemoteAuditTargetKind::Elicitation,
        RemoteActionClass::MutateFile => RemoteAuditTargetKind::WorkspaceFile,
        RemoteActionClass::MutateGit => RemoteAuditTargetKind::Git,
        RemoteActionClass::MutateTerminal => RemoteAuditTargetKind::Terminal,
        RemoteActionClass::ReadProviderSettings | RemoteActionClass::MutateProviderSettings => {
            RemoteAuditTargetKind::ProviderSettings
        }
        RemoteActionClass::ReadDeviceManagement | RemoteActionClass::MutateDeviceManagement => {
            RemoteAuditTargetKind::Device
        }
    }
}

fn audit_summary(summary: &str) -> String {
    summary.to_string()
}

fn remote_error(code: &'static str, message: &'static str) -> VibexError {
    VibexError::new(ErrorCategory::Remote, code, message)
}

/// Validates an operator-supplied runtime or device name.
///
/// The same bound is applied by the wire helper and by the store, so a name
/// that reached the database can always be replayed to a client.
fn normalized_display_name(value: &str) -> VibexResult<String> {
    vibex_core::normalize_remote_display_name(value).ok_or_else(|| {
        VibexError::validation(
            "remote_display_name_invalid",
            "display name must be non-empty, bounded, and free of control characters",
        )
    })
}

fn safe_remote_agent_auth_error(error: VibexError, message: &'static str) -> VibexError {
    let code = if !error.code.is_empty()
        && error.code.len() <= 128
        && error
            .code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        error.code
    } else {
        "agent_authentication_failed".to_string()
    };
    VibexError::new(error.category, code, message)
}

async fn health(State(dispatcher): State<RemoteDispatcher>) -> Json<RemoteHealthStatus> {
    Json(dispatcher.health())
}

async fn info(State(dispatcher): State<RemoteDispatcher>) -> Json<RemoteServiceInfo> {
    Json(dispatcher.info())
}

async fn agent(
    State(dispatcher): State<RemoteDispatcher>,
    Json(request): Json<RemoteRequestEnvelope>,
) -> Json<RemoteResponseEnvelope> {
    Json(dispatcher.dispatch(request).await)
}

async fn workbench(
    State(dispatcher): State<RemoteDispatcher>,
    Json(request): Json<RemoteRequestEnvelope>,
) -> Json<RemoteResponseEnvelope> {
    Json(dispatcher.dispatch(request).await)
}

async fn provider(
    State(dispatcher): State<RemoteDispatcher>,
    Json(request): Json<RemoteRequestEnvelope>,
) -> Json<RemoteResponseEnvelope> {
    Json(dispatcher.dispatch(request).await)
}

async fn ws(
    State(dispatcher): State<RemoteDispatcher>,
    upgrade: WebSocketUpgrade,
) -> impl IntoResponse {
    upgrade.on_upgrade(move |socket| handle_socket(socket, dispatcher))
}

async fn handle_socket(mut socket: WebSocket, dispatcher: RemoteDispatcher) {
    while let Some(frame) = socket.next().await {
        let response = match frame {
            Ok(Message::Text(text)) => handle_text_frame(&dispatcher, text.as_str()).await,
            Ok(Message::Binary(bytes)) => {
                handle_text_frame(&dispatcher, std::str::from_utf8(&bytes).unwrap_or("")).await
            }
            Ok(Message::Close(_)) => break,
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
            Err(_) => break,
        };

        let Ok(encoded) = serde_json::to_string(&response) else {
            break;
        };

        if socket.send(Message::Text(encoded.into())).await.is_err() {
            break;
        }
    }
}

async fn handle_text_frame(dispatcher: &RemoteDispatcher, text: &str) -> RemoteResponseEnvelope {
    match serde_json::from_str::<RemoteRequestEnvelope>(text) {
        Ok(request) => dispatcher.dispatch(request).await,
        Err(_) => invalid_envelope_response(),
    }
}

async fn handle_request(
    state: &RemoteRouterState,
    request: RemoteRequestEnvelope,
) -> RemoteResponseEnvelope {
    match request.operation {
        RemoteOperationKind::Handshake => {
            let payload = serde_json::to_value(RemoteHandshakeResponse {
                protocol_version: RemoteProtocolVersion::foundation(),
                server_name: state.config.service_name.clone(),
                server_version: state.config.server_version.clone(),
                capabilities: state.capabilities.clone(),
                server_time_ms: unix_timestamp_ms(),
            })
            .expect("remote handshake response is serializable");

            RemoteResponseEnvelope::ok(request.request_id, request.correlation_id, payload)
        }
        RemoteOperationKind::AgentSession => Box::pin(handle_agent_request(state, request)).await,
        RemoteOperationKind::WorkspaceFile
        | RemoteOperationKind::Git
        | RemoteOperationKind::Terminal => Box::pin(handle_workbench_request(state, request)).await,
        RemoteOperationKind::ProviderSettings => {
            Box::pin(handle_provider_request(state, request)).await
        }
        RemoteOperationKind::ScheduledTasks => {
            Box::pin(handle_scheduled_request(state, request)).await
        }
        RemoteOperationKind::Automation => {
            Box::pin(handle_automation_request(state, request)).await
        }
        _ => unsupported_operation_response(request),
    }
}

async fn handle_agent_request(
    state: &RemoteRouterState,
    request: RemoteRequestEnvelope,
) -> RemoteResponseEnvelope {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    let response = match decode_agent_request(&request) {
        Ok(agent_request) => {
            dispatch_agent_request(state, request_id, correlation_id, agent_request).await
        }
        Err(err) => Err(err),
    };

    match response {
        Ok(payload) => {
            RemoteResponseEnvelope::ok(request.request_id, request.correlation_id, payload)
        }
        Err(error) => {
            RemoteResponseEnvelope::error(request.request_id, request.correlation_id, error)
        }
    }
}

fn decode_agent_request(request: &RemoteRequestEnvelope) -> VibexResult<RemoteAgentRequest> {
    let payload = request.payload.clone().ok_or_else(|| {
        VibexError::validation(
            "remote_agent_payload_missing",
            "remote Agent operation requires a payload",
        )
    })?;

    serde_json::from_value(payload).map_err(|err| {
        VibexError::validation(
            "remote_agent_payload_invalid",
            "remote Agent operation payload is invalid",
        )
        .with_diagnostic("error", err.to_string())
    })
}

fn remote_worktree_path_identity(
    scope: &str,
    id: &str,
    exists: bool,
) -> vibex_core::GitPathIdentity {
    let label = format!("remote:{scope}:{id}");
    vibex_core::GitPathIdentity {
        original_path: label.clone(),
        normalized_path: label.clone(),
        canonical_path: None,
        filesystem_id: None,
        comparison_key: label,
        exists,
    }
}

fn remote_worktree_repository_identity(
    project_id: &vibex_core::ProjectId,
    identity: &vibex_core::GitRepositoryIdentity,
) -> vibex_core::GitRepositoryIdentity {
    vibex_core::GitRepositoryIdentity {
        repository_root: remote_worktree_path_identity(
            "repository",
            project_id.as_str(),
            identity.repository_root.exists,
        ),
        git_common_dir: remote_worktree_path_identity(
            "git-common-dir",
            project_id.as_str(),
            identity.git_common_dir.exists,
        ),
        comparison_key: format!("remote:repository:{}", project_id.as_str()),
    }
}

fn sanitize_remote_worktree_eligibility(
    mut eligibility: vibex_core::GitProjectEligibility,
) -> vibex_core::GitProjectEligibility {
    let project_path_exists = eligibility.project_canonical_path.exists;
    eligibility.project_canonical_path = remote_worktree_path_identity(
        "project",
        eligibility.project_id.as_str(),
        project_path_exists,
    );
    eligibility.repository_identity = eligibility
        .repository_identity
        .take()
        .map(|identity| remote_worktree_repository_identity(&eligibility.project_id, &identity));
    eligibility
}

fn sanitize_remote_worktree_snapshot(
    mut snapshot: vibex_core::GitWorktreeLifecycleSnapshot,
) -> vibex_core::GitWorktreeLifecycleSnapshot {
    snapshot.eligibility = sanitize_remote_worktree_eligibility(snapshot.eligibility);
    for managed in &mut snapshot.managed_worktrees {
        managed.repo_root = format!("remote:repository:{}", managed.project_id.as_str());
        managed.worktree_path = format!("remote:worktree:{}", managed.worktree_id.as_str());
        managed.repository_identity = managed
            .repository_identity
            .take()
            .map(|identity| remote_worktree_repository_identity(&managed.project_id, &identity));
        managed.worktree_path_identity = managed.worktree_path_identity.take().map(|identity| {
            remote_worktree_path_identity("worktree", managed.worktree_id.as_str(), identity.exists)
        });
    }
    for operation in &mut snapshot.operations {
        operation.worktree_path = operation.worktree_path.as_ref().map(|_| {
            format!(
                "remote:worktree-operation:{}",
                operation.operation_id.as_str()
            )
        });
        operation.detail.idempotency_key = None;
        operation.detail.request_fingerprint = None;
        operation.detail.repository_identity = None;
        operation.detail.source_path_identity = None;
        operation.detail.target_path_identity = None;
        operation.detail.lock_keys.clear();
        operation.detail.preflight_revision = None;
        operation.detail.lease_owner = None;
        operation.detail.lease_expires_at_ms = None;
        operation.detail.queue_key = None;
    }
    for readiness in &mut snapshot.readiness {
        for check in &mut readiness.checks {
            check.command = "recorded-check".to_string();
        }
    }
    snapshot
}

async fn handle_workbench_request(
    state: &RemoteRouterState,
    request: RemoteRequestEnvelope,
) -> RemoteResponseEnvelope {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    let response = match decode_workbench_request(&request) {
        Ok(workbench_request) => {
            dispatch_workbench_request(state, request_id, correlation_id, workbench_request).await
        }
        Err(err) => Err(err),
    };

    match response {
        Ok(payload) => {
            RemoteResponseEnvelope::ok(request.request_id, request.correlation_id, payload)
        }
        Err(error) => {
            RemoteResponseEnvelope::error(request.request_id, request.correlation_id, error)
        }
    }
}

fn decode_workbench_request(
    request: &RemoteRequestEnvelope,
) -> VibexResult<RemoteWorkbenchRequest> {
    let payload = request.payload.clone().ok_or_else(|| {
        VibexError::validation(
            "remote_workbench_payload_missing",
            "remote workbench operation requires a payload",
        )
    })?;

    serde_json::from_value(payload).map_err(|err| {
        VibexError::validation(
            "remote_workbench_payload_invalid",
            "remote workbench operation payload is invalid",
        )
        .with_diagnostic("error", err.to_string())
    })
}

async fn handle_provider_request(
    state: &RemoteRouterState,
    request: RemoteRequestEnvelope,
) -> RemoteResponseEnvelope {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    let response = match decode_provider_request(&request) {
        Ok(provider_request) => {
            dispatch_provider_request(state, request_id, correlation_id, provider_request).await
        }
        Err(err) => Err(err),
    };

    match response {
        Ok(payload) => {
            RemoteResponseEnvelope::ok(request.request_id, request.correlation_id, payload)
        }
        Err(error) => {
            RemoteResponseEnvelope::error(request.request_id, request.correlation_id, error)
        }
    }
}

fn decode_provider_request(request: &RemoteRequestEnvelope) -> VibexResult<RemoteProviderRequest> {
    let payload = request.payload.clone().ok_or_else(|| {
        VibexError::validation(
            "remote_provider_payload_missing",
            "remote Provider settings operation requires a payload",
        )
    })?;

    serde_json::from_value(payload).map_err(|err| {
        VibexError::validation(
            "remote_provider_payload_invalid",
            "remote Provider settings operation payload is invalid",
        )
        .with_diagnostic("error", err.to_string())
    })
}

async fn handle_automation_request(
    state: &RemoteRouterState,
    request: RemoteRequestEnvelope,
) -> RemoteResponseEnvelope {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    let payload = request.payload.clone().unwrap_or(serde_json::Value::Null);
    let decoded = match serde_json::from_value::<vibex_core::RemoteAutomationRequest>(payload) {
        Ok(decoded) => decoded,
        Err(_) => return unsupported_operation_response(request),
    };
    match dispatch_automation_request(state, request_id, correlation_id, decoded).await {
        Ok(payload) => {
            RemoteResponseEnvelope::ok(request.request_id, request.correlation_id, payload)
        }
        Err(error) => {
            RemoteResponseEnvelope::error(request.request_id, request.correlation_id, error)
        }
    }
}

async fn dispatch_automation_request(
    state: &RemoteRouterState,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: vibex_core::RemoteAutomationRequest,
) -> VibexResult<serde_json::Value> {
    let runtime = state.provider.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_automation_unavailable",
            "automation management is not available on this service",
        )
    })?;
    let source = state.automation.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_automation_unavailable",
            "automation management is not available on this service",
        )
    })?;
    let action = if request.is_mutation() {
        RemoteActionClass::MutateProviderSettings
    } else {
        RemoteActionClass::ReadProviderSettings
    };
    macro_rules! authorize {
        ($auth:expr) => {
            authorize_provider_action(
                runtime,
                $auth,
                action,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?
        };
    }
    macro_rules! audited {
        ($auth:expr, $label:expr, $result:expr) => {{
            let auth = authorize!($auth);
            let result = $result;
            audit_provider_mutation(
                runtime,
                &auth,
                $label.to_string(),
                "Automation changed from a paired device",
                result.is_ok(),
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            result?
        }};
    }
    match request {
        vibex_core::RemoteAutomationRequest::ListGraphs(request) => {
            authorize!(request.auth);
            let graphs = source.list_graphs(request.request).await?;
            serde_json::to_value(vibex_core::RemoteAutomationGraphListResponse { graphs })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::CreateGraph(request) => {
            let graph = audited!(
                request.auth,
                "automation:create",
                source.create_graph(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationGraphResponse { graph })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::UpdateGraph(request) => {
            let graph_id = request.request.id.clone();
            let graph = audited!(
                request.auth,
                format!("automation:{graph_id}"),
                source.update_graph(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationGraphResponse { graph })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::ReplaceDefinition(request) => {
            let graph_id = request.request.graph_id.clone();
            let graph = audited!(
                request.auth,
                format!("automation:{graph_id}"),
                source.replace_definition(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationGraphResponse { graph })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::SetStatus(request) => {
            let graph_id = request.graph_id.clone();
            let graph = audited!(
                request.auth,
                format!("automation:{graph_id}"),
                source.set_status(&request.graph_id, request.status).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationGraphResponse { graph })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::ArchiveGraph(request) => {
            let graph_id = request.graph_id.clone();
            let graph = audited!(
                request.auth,
                format!("automation:{graph_id}"),
                source.archive_graph(&request.graph_id).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationGraphResponse { graph })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::ListRuns(request) => {
            authorize!(request.auth);
            let runs = source.list_runs(request.request).await?;
            serde_json::to_value(vibex_core::RemoteAutomationRunListResponse { runs })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::ListSteps(request) => {
            authorize!(request.auth);
            let steps = source.list_steps(request.request).await?;
            serde_json::to_value(vibex_core::RemoteAutomationStepListResponse { steps })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::StartRun(request) => {
            let run = audited!(
                request.auth,
                "automation:start-run",
                source.start_run(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationRunResponse { run })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::ResumeRun(request) => {
            let run = audited!(
                request.auth,
                "automation:resume-run",
                source.resume_run(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationRunResponse { run })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteAutomationRequest::CancelRun(request) => {
            let run = audited!(
                request.auth,
                "automation:cancel-run",
                source.cancel_run(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteAutomationRunResponse { run })
                .map_err(remote_payload_encode_error)
        }
    }
}

async fn handle_scheduled_request(
    state: &RemoteRouterState,
    request: RemoteRequestEnvelope,
) -> RemoteResponseEnvelope {
    let request_id = request.request_id.clone();
    let correlation_id = request.correlation_id.clone();
    let payload = request.payload.clone().unwrap_or(serde_json::Value::Null);
    let decoded = match serde_json::from_value::<vibex_core::RemoteScheduledRequest>(payload) {
        Ok(decoded) => decoded,
        Err(_) => {
            return unsupported_operation_response(request);
        }
    };
    match dispatch_scheduled_request(state, request_id, correlation_id, decoded).await {
        Ok(payload) => {
            RemoteResponseEnvelope::ok(request.request_id, request.correlation_id, payload)
        }
        Err(error) => {
            RemoteResponseEnvelope::error(request.request_id, request.correlation_id, error)
        }
    }
}

async fn dispatch_scheduled_request(
    state: &RemoteRouterState,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: vibex_core::RemoteScheduledRequest,
) -> VibexResult<serde_json::Value> {
    let provider = state.provider.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_scheduled_tasks_unavailable",
            "scheduled task management is not available on this service",
        )
    })?;
    let source = state.scheduled_tasks.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_scheduled_tasks_unavailable",
            "scheduled task management is not available on this service",
        )
    })?;
    let mutate = request.is_mutation();
    let action = if mutate {
        RemoteActionClass::MutateProviderSettings
    } else {
        RemoteActionClass::ReadProviderSettings
    };
    macro_rules! authorize {
        ($auth:expr) => {
            authorize_provider_action(
                provider,
                $auth,
                action,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?
        };
    }
    // The audit trail records which device changed the authoritative task store.
    macro_rules! audited {
        ($auth:expr, $label:expr, $result:expr) => {{
            let auth = authorize!($auth);
            let result = $result;
            audit_provider_mutation(
                provider,
                &auth,
                $label.to_string(),
                "Scheduled task changed from a paired device",
                result.is_ok(),
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            result?
        }};
    }
    match request {
        vibex_core::RemoteScheduledRequest::List(request) => {
            authorize!(request.auth);
            let tasks = source.list(request.request).await?;
            serde_json::to_value(vibex_core::RemoteScheduledListResponse { tasks })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::Create(request) => {
            let task_id = request.request.title.clone();
            let task = audited!(
                request.auth,
                format!("scheduled_task:{task_id}"),
                source.create(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteScheduledTaskResponse { task })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::Update(request) => {
            let task_id = request.request.id.clone();
            let task = audited!(
                request.auth,
                format!("scheduled_task:{task_id}"),
                source.update(request.request).await
            );
            serde_json::to_value(vibex_core::RemoteScheduledTaskResponse { task })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::SetStatus(request) => {
            let task_id = request.task_id.clone();
            let task = audited!(
                request.auth,
                format!("scheduled_task:{task_id}"),
                source.set_status(&request.task_id, request.paused).await
            );
            serde_json::to_value(vibex_core::RemoteScheduledTaskResponse { task })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::Delete(request) => {
            let task_id = request.task_id.clone();
            audited!(
                request.auth,
                format!("scheduled_task:{task_id}"),
                source.delete(&request.task_id).await
            );
            serde_json::to_value(vibex_core::RemoteScheduledDeleteResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::ListRuns(request) => {
            authorize!(request.auth);
            let runs = source.list_runs(request.request).await?;
            serde_json::to_value(vibex_core::RemoteScheduledRunListResponse { runs })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::ListAttention(request) => {
            authorize!(request.auth);
            let attention = source.list_attention(request.request).await?;
            serde_json::to_value(vibex_core::RemoteScheduledAttentionListResponse { attention })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::ListAudit(request) => {
            authorize!(request.auth);
            let audit = source.list_audit(request.request).await?;
            serde_json::to_value(vibex_core::RemoteScheduledAuditListResponse { audit })
                .map_err(remote_payload_encode_error)
        }
        vibex_core::RemoteScheduledRequest::ClaimDue(request) => {
            let task_id = request.task_id.clone();
            let run = audited!(
                request.auth,
                format!("scheduled_task:{task_id}"),
                source.claim_due(&request.task_id, request.now_ms).await
            );
            serde_json::to_value(vibex_core::RemoteScheduledClaimDueResponse { run })
                .map_err(remote_payload_encode_error)
        }
    }
}

async fn dispatch_provider_request(
    state: &RemoteRouterState,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let runtime = state.provider.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_provider_settings_unavailable",
            "remote Provider settings APIs are not available on this service",
        )
    })?;

    match request {
        request @ (RemoteProviderRequest::ListAgentSummaries(..)
        | RemoteProviderRequest::ListProfiles(..)
        | RemoteProviderRequest::PreviewInjection(..)
        | RemoteProviderRequest::ProjectionCapability(..)
        | RemoteProviderRequest::ProjectionPreview(..)
        | RemoteProviderRequest::StartRuntimeProbe(..)
        | RemoteProviderRequest::GetRuntimeProbe(..)
        | RemoteProviderRequest::ListRuntimeProbes(..)
        | RemoteProviderRequest::CancelRuntimeProbe(..)
        | RemoteProviderRequest::ListHealthSummaries(..)
        | RemoteProviderRequest::RunHealthProbes(..)
        | RemoteProviderRequest::ListUsageSummaries(..)
        | RemoteProviderRequest::ListFailoverRecommendations(..)
        | RemoteProviderRequest::ListAgents(..)
        | RemoteProviderRequest::CreateCustomAgent(..)
        | RemoteProviderRequest::DeleteCustomAgent(..)
        | RemoteProviderRequest::ListModelProviderProfiles(..)
        | RemoteProviderRequest::CreateModelProviderProfile(..)
        | RemoteProviderRequest::UpdateModelProviderProfile(..)
        | RemoteProviderRequest::ListAgentRuntimeProfiles(..)
        | RemoteProviderRequest::CreateAgentRuntimeProfile(..)
        | RemoteProviderRequest::UpdateAgentRuntimeProfile(..)
        | RemoteProviderRequest::ListAgentModelProviderBindings(..)
        | RemoteProviderRequest::CreateAgentModelProviderBinding(..)
        | RemoteProviderRequest::UpdateAgentModelProviderBinding(..)
        | RemoteProviderRequest::BindAgentModelProvider(..)) => {
            Box::pin(dispatch_provider_request_part_1(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteProviderRequest::DeleteAgentModelProviderProfile(..)
        | RemoteProviderRequest::GetAgentModelProviderDisplayOrder(..)
        | RemoteProviderRequest::SetAgentModelProviderDisplayOrder(..)
        | RemoteProviderRequest::TestAgentModelProviderProfile(..)
        | RemoteProviderRequest::FetchAgentModelProviderProfileModels(..)
        | RemoteProviderRequest::FetchAgentModelProviderDraftModels(..)
        | RemoteProviderRequest::ListCapabilitySummaries(..)
        | RemoteProviderRequest::RunCapabilityProbes(..)
        | RemoteProviderRequest::ListMcpServers(..)
        | RemoteProviderRequest::CreateMcpServer(..)
        | RemoteProviderRequest::UpdateMcpServer(..)
        | RemoteProviderRequest::DeleteMcpServer(..)
        | RemoteProviderRequest::SetMcpServerAgentMatrix(..)
        | RemoteProviderRequest::ListMcpServerAgentMatrix(..)
        | RemoteProviderRequest::DiscoverMcpSources(..)
        | RemoteProviderRequest::ImportMcpServers(..)
        | RemoteProviderRequest::ValidateMcpServer(..)
        | RemoteProviderRequest::SkillList(..)
        | RemoteProviderRequest::SkillCreate(..)
        | RemoteProviderRequest::SkillUpdate(..)
        | RemoteProviderRequest::SkillDelete(..)
        | RemoteProviderRequest::SkillAgentMatrixSet(..)
        | RemoteProviderRequest::SkillAgentMatrixList(..)
        | RemoteProviderRequest::SkillDiscover(..)
        | RemoteProviderRequest::SkillImport(..)
        | RemoteProviderRequest::SkillValidate(..)) => {
            Box::pin(dispatch_provider_request_part_2(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteProviderRequest::McpMarketSearch(..)
        | RemoteProviderRequest::McpMarketIcon(..)
        | RemoteProviderRequest::McpMarketInstall(..)
        | RemoteProviderRequest::SkillMarketSearch(..)
        | RemoteProviderRequest::MarketAsset(..)
        | RemoteProviderRequest::SkillMarketSummary(..)
        | RemoteProviderRequest::SkillMarketDocument(..)
        | RemoteProviderRequest::SkillMarketInstall(..)
        | RemoteProviderRequest::PromptList(..)
        | RemoteProviderRequest::PromptCreate(..)
        | RemoteProviderRequest::PromptUpdate(..)
        | RemoteProviderRequest::PromptDelete(..)
        | RemoteProviderRequest::PromptValidate(..)
        | RemoteProviderRequest::PromptRecordUsage(..)
        | RemoteProviderRequest::HookList(..)
        | RemoteProviderRequest::HookCreate(..)
        | RemoteProviderRequest::HookUpdate(..)
        | RemoteProviderRequest::HookDelete(..)
        | RemoteProviderRequest::HookPreviewInstall(..)
        | RemoteProviderRequest::RefreshDetectedAgentVersions(..)
        | RemoteProviderRequest::ListAgentCatalog(..)
        | RemoteProviderRequest::ListAcpCatalogPresets(..)
        | RemoteProviderRequest::GetAcpProfileConfig(..)
        | RemoteProviderRequest::UpdateAcpProfileConfig(..)
        | RemoteProviderRequest::PreviewNativeImport(..)
        | RemoteProviderRequest::CreateProfileFromImport(..)) => {
            Box::pin(dispatch_provider_request_part_3(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteProviderRequest::PreviewNativeExport(..)
        | RemoteProviderRequest::ApplyNativeExport(..)
        | RemoteProviderRequest::RollbackNativeExport(..)
        | RemoteProviderRequest::ListNativeExports(..)
        | RemoteProviderRequest::CreateAgentModelProviderProfile(..)
        | RemoteProviderRequest::UpdateAgentModelProviderProfile(..)
        | RemoteProviderRequest::MutateAgentModelProviderProfileSecret(..)
        | RemoteProviderRequest::GetAgentModelProviderProfileSecret(..)
        | RemoteProviderRequest::UpdateAgentConfig(..)
        | RemoteProviderRequest::RefreshAgentSnapshot(..)
        | RemoteProviderRequest::ProbeAgentRuntimeOptions(..)
        | RemoteProviderRequest::DiscoverOwnedModelCatalog(..)
        | RemoteProviderRequest::InstallManagedAgent(..)
        | RemoteProviderRequest::RollbackManagedAgent(..)
        | RemoteProviderRequest::CheckManagedAgentUpdate(..)
        | RemoteProviderRequest::UninstallManagedAgent(..)
        | RemoteProviderRequest::DeleteAgentAuthCatalog(..)
        | RemoteProviderRequest::ManagementSnapshot(..)
        | RemoteProviderRequest::ModelCapabilitySuggestion(..)
        | RemoteProviderRequest::CatalogOfferedModels(..)
        | RemoteProviderRequest::ModelCanonicalIds(..)
        | RemoteProviderRequest::ModelGatewaySnapshot(..)
        | RemoteProviderRequest::UpdateModelGatewaySettings(..)
        | RemoteProviderRequest::AddModelProviderCredential(..)
        | RemoteProviderRequest::RemoveModelProviderCredential(..)
        | RemoteProviderRequest::SetModelGatewayEnabled(..)) => {
            Box::pin(dispatch_provider_request_part_4(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteProviderRequest::SetModelGatewayAgent(..)
        | RemoteProviderRequest::ListModelGatewayRequests(..)
        | RemoteProviderRequest::AnswerModelGatewayFailover(..)
        | RemoteProviderRequest::ClearModelGatewayRequests(..)
        | RemoteProviderRequest::OperatorStatus(..)
        | RemoteProviderRequest::UpdateOperatorConfig(..)
        | RemoteProviderRequest::ListOperatorPrincipals(..)
        | RemoteProviderRequest::IssueOperatorToken(..)
        | RemoteProviderRequest::RotateOperatorToken(..)
        | RemoteProviderRequest::UpdateOperatorPrincipal(..)
        | RemoteProviderRequest::RevokeOperatorPrincipal(..)
        | RemoteProviderRequest::DeleteOperatorPrincipal(..)
        | RemoteProviderRequest::RevealOperatorTokenSecret(..)
        | RemoteProviderRequest::ListOperatorAudit(..)
        | RemoteProviderRequest::MutateProviderCredentialSecret(..)
        | RemoteProviderRequest::GetProviderCredentialSecret(..)
        | RemoteProviderRequest::SetAgentModelProviderDefault(..)
        | RemoteProviderRequest::GetAgentModelSourceDefault(..)
        | RemoteProviderRequest::SetAgentModelSourceDefault(..)
        | RemoteProviderRequest::ClearAgentModelSourceDefault(..)
        | RemoteProviderRequest::FetchModelProviderProfileModels(..)
        | RemoteProviderRequest::TestModelProviderProfile(..)
        | RemoteProviderRequest::TestModelProviderCredential(..)) => {
            Box::pin(dispatch_provider_request_part_5(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteProviderRequest::DeleteModelProviderProfile(..)
        | RemoteProviderRequest::ModelGatewayInflight(..)
        | RemoteProviderRequest::ListModelRoutes(..)
        | RemoteProviderRequest::ListAllAgentModelRouteBindings(..)
        | RemoteProviderRequest::CreateModelRoute(..)
        | RemoteProviderRequest::UpdateModelRoute(..)
        | RemoteProviderRequest::DeleteModelRoute(..)
        | RemoteProviderRequest::BindAgentModelRoute(..)
        | RemoteProviderRequest::UnbindAgentModelRoute(..)
        | RemoteProviderRequest::SetAgentDefaultModelRoute(..)
        | RemoteProviderRequest::ModelCatalogStatus(..)
        | RemoteProviderRequest::RefreshModelCatalog(..)
        | RemoteProviderRequest::TestModelProviderProxy(..)
        | RemoteProviderRequest::ProbeModelProviderEndpoints(..)
        | RemoteProviderRequest::GetAgentModelProviderProfileDetail(..)
        | RemoteProviderRequest::HelperComplete(..)
        | RemoteProviderRequest::SpeechStatus(..)
        | RemoteProviderRequest::PrepareSpeech(..)
        | RemoteProviderRequest::TranscribeAudio(..)
        | RemoteProviderRequest::RelayStatus(..)
        | RemoteProviderRequest::ListImChannels(..)
        | RemoteProviderRequest::CreateImChannel(..)
        | RemoteProviderRequest::SetImChannelEnabled(..)
        | RemoteProviderRequest::SetImChannelBotToken(..)
        | RemoteProviderRequest::SetImChannelAppSecret(..)
        | RemoteProviderRequest::DeleteImChannel(..)
        | RemoteProviderRequest::SetImChannelDefaultSession(..)
        | RemoteProviderRequest::SetImChannelEventFilter(..)
        | RemoteProviderRequest::SetImChannelLocale(..)
        | RemoteProviderRequest::TestImChannel(..)
        | RemoteProviderRequest::CreateImPairingCode(..)
        | RemoteProviderRequest::ListImPrincipals(..)
        | RemoteProviderRequest::RevokeImPrincipal(..)
        | RemoteProviderRequest::ListImBindings(..)
        | RemoteProviderRequest::RevokeImBinding(..)
        | RemoteProviderRequest::ListComputeWorkers(..)
        | RemoteProviderRequest::ListComputeJobs(..)
        | RemoteProviderRequest::SetComputeWorkerEnabled(..)
        | RemoteProviderRequest::CancelComputeJob(..)
        | RemoteProviderRequest::CreateComputeWorkerPairingCode(..)
        | RemoteProviderRequest::GetStorageUsage(..)
        | RemoteProviderRequest::ClearStorage(..)
        | RemoteProviderRequest::GetNetworkProxy(..)
        | RemoteProviderRequest::SetNetworkProxy(..)
        | RemoteProviderRequest::TestNetworkProxy(..)
        | RemoteProviderRequest::GetAgentUpdateSnapshot(..)
        | RemoteProviderRequest::GetAgentUpdateSettings(..)
        | RemoteProviderRequest::SetAgentUpdateSettings(..)
        | RemoteProviderRequest::CheckAllAgentUpdates(..)
        | RemoteProviderRequest::UpdateAllAgents(..)
        | RemoteProviderRequest::UpdateAgent(..)
        | RemoteProviderRequest::RollbackAgent(..)
        | RemoteProviderRequest::SkipAgentVersion(..)
        | RemoteProviderRequest::CancelPendingAgentUpdate(..)
        | RemoteProviderRequest::DismissCompletedAgentUpdates(..)) => {
            Box::pin(dispatch_provider_request_part_6(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
    }
}

#[inline(never)]
async fn dispatch_provider_request_part_1(
    state: &RemoteRouterState,
    runtime: &RemoteProviderRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let service = runtime.service();
    match request {
        RemoteProviderRequest::ListAgentSummaries(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let agents = service
                .list_agents(vibex_core::AgentListRequest {
                    include_disabled: request.include_disabled,
                })?
                .agents
                .iter()
                .map(vibex_core::RemoteAgentConfigSummary::from)
                .collect();
            serde_json::to_value(vibex_core::RemoteAgentConfigSummaryListResponse { agents })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListProfiles(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let profiles = service
                .list_profiles()?
                .into_iter()
                .map(|profile| profile.summary())
                .collect();
            serde_json::to_value(RemoteProviderProfileListResponse { profiles })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PreviewInjection(mut request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            request.request.persist = false;
            let preview = service.preview_injection(request.request)?;
            serde_json::to_value(RemoteProviderInjectionPreviewResponse { preview })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ProjectionCapability(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let capability = service.agent_provider_projection_capability(request.request)?;
            serde_json::to_value(RemoteAgentProjectionCapabilityResponse { capability })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ProjectionPreview(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let preview = service.preview_agent_provider_projection(request.request)?;
            serde_json::to_value(RemoteAgentProjectionPreviewResponse { preview })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::StartRuntimeProbe(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = remote_runtime_probe_source(state)?;
            let result = source.start_runtime_probe(request.request).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_runtime_probe_start",
                "Agent runtime probe requested".to_string(),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(RemoteAgentRuntimeProbeStartResponse { probe: result? })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetRuntimeProbe(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let probe = remote_runtime_probe_source(state)?
                .get_runtime_probe(request.probe_id)
                .await?;
            serde_json::to_value(RemoteAgentRuntimeProbeGetResponse { probe })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListRuntimeProbes(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let probes = remote_runtime_probe_source(state)?
                .list_runtime_probes(request.request)
                .await?;
            serde_json::to_value(RemoteAgentRuntimeProbeListResponse { probes })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CancelRuntimeProbe(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_runtime_probe_source(state)?
                .cancel_runtime_probe(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_runtime_probe_cancel",
                "Agent runtime probe cancellation requested".to_string(),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(RemoteAgentRuntimeProbeCancelResponse { probe: result? })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListHealthSummaries(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let summaries = service.list_health_summaries()?;
            serde_json::to_value(RemoteProviderHealthSummaryListResponse { summaries })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RunHealthProbes(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let probe_count = request
                .request
                .probe_kinds
                .as_ref()
                .map_or(0, std::vec::Vec::len);
            let profile_count = request
                .request
                .provider_profile_ids
                .as_ref()
                .map_or(0, std::vec::Vec::len);
            let result =
                run_provider_blocking(move || service.run_health_probes(request.request)).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "provider_run_health_probes",
                format!(
                    "Provider health probes: {profile_count} selected profile(s), {probe_count} selected probe kind(s)"
                ),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(RemoteProviderRunHealthProbesResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListUsageSummaries(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let summaries = service.list_usage_summaries(request.request)?;
            serde_json::to_value(RemoteProviderUsageSummaryListResponse { summaries })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListFailoverRecommendations(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let recommendations = service.list_failover_recommendations(request.request)?;
            serde_json::to_value(RemoteProviderFailoverRecommendationListResponse {
                recommendations,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListAgents(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let agents = service
                .list_agents(vibex_core::AgentListRequest {
                    include_disabled: request.include_disabled,
                })?
                .agents
                .into_iter()
                .map(vibex_core::redact_agent_snapshot_for_remote)
                .collect();
            serde_json::to_value(vibex_core::RemoteAgentListResponse { agents })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateCustomAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.create_custom_agent(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("custom_agent:{agent_id}"),
                "Custom Agent created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let agent = vibex_core::redact_agent_snapshot_for_remote(result?);
            serde_json::to_value(vibex_core::RemoteCustomAgentCreateResponse { agent })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DeleteCustomAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.delete_custom_agent(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("custom_agent:{agent_id}"),
                "Custom Agent deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteCustomAgentDeleteResponse { agent_id })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListModelProviderProfiles(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let profiles = service.list_model_provider_profiles()?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileListResponse { profiles })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateModelProviderProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.create_model_provider_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                result
                    .as_ref()
                    .map(|profile| format!("model_provider:{}", profile.id))
                    .unwrap_or_else(|_| "model_provider:create".to_string()),
                "Model provider profile created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateModelProviderProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.request.profile.id.clone();
            let result = service.update_model_provider_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("model_provider:{profile_id}"),
                "Model provider profile updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListAgentRuntimeProfiles(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let profiles = service.list_agent_runtime_profiles(&request.agent_id)?;
            serde_json::to_value(vibex_core::RemoteAgentRuntimeProfileListResponse { profiles })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateAgentRuntimeProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.version_identity.route.agent_id.clone();
            let result = service.create_agent_runtime_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_runtime_profile:{agent_id}"),
                "Agent runtime profile created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteAgentRuntimeProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAgentRuntimeProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.request.profile.id.clone();
            let result = service.update_agent_runtime_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_runtime_profile:{profile_id}"),
                "Agent runtime profile updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteAgentRuntimeProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListAgentModelProviderBindings(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let bindings = service.list_agent_model_provider_bindings(request.request)?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderBindingListResponse {
                bindings,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateAgentModelProviderBinding(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.create_agent_model_provider_binding(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_binding:{agent_id}"),
                "Agent model provider binding created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let binding = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderBindingResponse { binding })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAgentModelProviderBinding(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let binding_id = request.request.binding.id.clone();
            let result = service.update_agent_model_provider_binding(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_binding:{binding_id}"),
                "Agent model provider binding updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let binding = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderBindingResponse { binding })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::BindAgentModelProvider(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let subject = format!(
                "agent_model_provider_binding:{}",
                request.request.agent_id.as_str()
            );
            let result = service.bind_provider_to_agent(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                subject,
                "Agent model provider bound to an Agent from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderBindResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_provider_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_provider_request_part_2(
    _state: &RemoteRouterState,
    runtime: &RemoteProviderRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let service = runtime.service();
    match request {
        RemoteProviderRequest::DeleteAgentModelProviderProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.request.provider_profile_id.clone();
            let result = service.delete_agent_model_provider_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_profile:{profile_id}"),
                "Agent model provider profile deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderProfileDeleteResponse {
                deleted: true,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAgentModelProviderDisplayOrder(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let order = service.get_agent_model_provider_display_order(request.request)?;
            serde_json::to_value(
                vibex_core::RemoteAgentModelProviderDisplayOrderGetResponse { order },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetAgentModelProviderDisplayOrder(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.set_agent_model_provider_display_order(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_display_order:{agent_id}"),
                "Agent model provider display order updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let order = result?;
            serde_json::to_value(
                vibex_core::RemoteAgentModelProviderDisplayOrderSetResponse { order },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TestAgentModelProviderProfile(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = run_provider_blocking(move || {
                service.test_agent_model_provider_profile(request.request)
            })
            .await?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderProfileTestResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::FetchAgentModelProviderProfileModels(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let response = run_provider_blocking(move || {
                service.fetch_agent_model_provider_profile_models(request.request)
            })
            .await?;
            serde_json::to_value(
                vibex_core::RemoteAgentModelProviderProfileFetchModelsResponse { response },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::FetchAgentModelProviderDraftModels(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let response = run_provider_blocking(move || {
                service.fetch_agent_model_provider_draft_models(request.request)
            })
            .await?;
            serde_json::to_value(
                vibex_core::RemoteAgentModelProviderDraftFetchModelsResponse { response },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListCapabilitySummaries(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let summaries = service.list_capability_summaries()?;
            serde_json::to_value(vibex_core::RemoteProviderCapabilitySummaryListResponse {
                summaries,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RunCapabilityProbes(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.run_capability_probes(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "provider_capability_probe".to_string(),
                "Provider capability probes run from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteProviderRunCapabilityProbesResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListMcpServers(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let servers = service.list_mcp_servers()?;
            serde_json::to_value(vibex_core::RemoteProviderMcpListResponse { servers })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateMcpServer(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let name = request.request.display_name.clone();
            let result = service.create_mcp_server(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("mcp_server:{name}"),
                "MCP server created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let server = result?;
            serde_json::to_value(vibex_core::RemoteProviderMcpMutationResponse { server })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateMcpServer(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let id = request.request.mcp_server_id.clone();
            let result = service.update_mcp_server(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("mcp_server:{id}"),
                "MCP server updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let server = result?;
            serde_json::to_value(vibex_core::RemoteProviderMcpMutationResponse { server })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DeleteMcpServer(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let id = request.request.mcp_server_id.clone();
            let result = service.delete_mcp_server(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("mcp_server:{id}"),
                "MCP server deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteProviderMcpDeleteResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetMcpServerAgentMatrix(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let id = request.request.mcp_server_id.clone();
            let result = service.set_mcp_server_agent_matrix(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("mcp_server:{id}"),
                "MCP server Agent matrix updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let server = result?;
            serde_json::to_value(vibex_core::RemoteProviderMcpMutationResponse { server })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListMcpServerAgentMatrix(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let matrix = service.list_mcp_server_agent_matrix(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderMcpAgentMatrixListResponse { matrix })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DiscoverMcpSources(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let discovery = service.discover_mcp_sources(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderMcpDiscoverResponse { discovery })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ImportMcpServers(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.import_mcp_servers(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "mcp_server_import".to_string(),
                "MCP servers imported from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteProviderMcpImportResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ValidateMcpServer(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = service.validate_mcp_server(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderMcpValidateResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillList(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_skills()?;
            serde_json::to_value(vibex_core::RemoteProviderSkillListResponse { skills: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillCreate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.create_skill(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "skill".to_string(),
                "Skill created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderSkillCreateResponse { skill: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillUpdate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.update_skill(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "skill".to_string(),
                "Skill updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderSkillUpdateResponse { skill: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillDelete(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.delete_skill(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "skill".to_string(),
                "Skill deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteProviderSkillDeleteResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillAgentMatrixSet(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.set_skill_agent_matrix(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "skill".to_string(),
                "Skill Agent matrix updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderSkillAgentMatrixSetResponse {
                skill: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillAgentMatrixList(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_skill_agent_matrix(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderSkillAgentMatrixListResponse {
                matrix: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillDiscover(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.discover_skill_sources(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderSkillDiscoverResponse {
                discovery: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillImport(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.import_skills(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "skill_import".to_string(),
                "Skills imported from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderSkillImportResponse { result: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillValidate(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.validate_skill(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderSkillValidateResponse { result: value })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_provider_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_provider_request_part_3(
    _state: &RemoteRouterState,
    runtime: &RemoteProviderRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let service = runtime.service();
    match request {
        RemoteProviderRequest::McpMarketSearch(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = run_market_blocking(move || service.search_mcp_market(request.request))?;
            serde_json::to_value(vibex_core::RemoteProviderMcpMarketSearchResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::McpMarketIcon(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let entry_id = request.entry_id;
            let result = run_market_blocking(move || service.mcp_market_icon(&entry_id))?;
            serde_json::to_value(vibex_core::RemoteProviderMcpMarketIconResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::McpMarketInstall(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result =
                run_market_blocking(move || service.install_mcp_market_entry(request.request));
            audit_provider_mutation(
                runtime,
                &auth,
                "mcp_market_install".to_string(),
                "MCP server installed from the market on a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteProviderMcpMarketInstallResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillMarketSearch(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = run_market_blocking(move || service.search_skill_market(request.request))?;
            serde_json::to_value(vibex_core::RemoteProviderSkillMarketSearchResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::MarketAsset(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let icon_url = request.icon_url;
            let result = run_market_blocking(move || service.market_asset(&icon_url))?;
            serde_json::to_value(vibex_core::RemoteProviderMarketAssetResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillMarketSummary(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result =
                run_market_blocking(move || service.skill_market_summaries(request.request))?;
            serde_json::to_value(vibex_core::RemoteProviderSkillMarketSummaryResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillMarketDocument(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let document =
                run_market_blocking(move || service.skill_market_document(request.request))?;
            serde_json::to_value(vibex_core::RemoteProviderSkillMarketDocumentResponse { document })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkillMarketInstall(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result =
                run_market_blocking(move || service.install_skill_market_entry(request.request));
            audit_provider_mutation(
                runtime,
                &auth,
                "skill_market_install".to_string(),
                "Skill installed from the market on a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteProviderSkillMarketInstallResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PromptList(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_prompts()?;
            serde_json::to_value(vibex_core::RemoteProviderPromptListResponse { prompts: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PromptCreate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.create_prompt(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "prompt".to_string(),
                "Prompt created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderPromptCreateResponse { prompt: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PromptUpdate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.update_prompt(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "prompt".to_string(),
                "Prompt updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderPromptUpdateResponse { prompt: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PromptDelete(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.delete_prompt(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "prompt".to_string(),
                "Prompt deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteProviderPromptDeleteResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PromptValidate(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.validate_prompt(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderPromptValidateResponse { result: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PromptRecordUsage(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.record_prompt_usage(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "prompt".to_string(),
                "Prompt quick-phrase usage recorded from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let usage = result?;
            serde_json::to_value(vibex_core::RemoteProviderPromptRecordUsageResponse { usage })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::HookList(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_hooks()?;
            serde_json::to_value(vibex_core::RemoteProviderHookListResponse { hooks: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::HookCreate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.create_hook(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "hook".to_string(),
                "Hook created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderHookCreateResponse { hook: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::HookUpdate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.update_hook(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "hook".to_string(),
                "Hook updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderHookUpdateResponse { hook: value })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::HookDelete(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.delete_hook(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "hook".to_string(),
                "Hook deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteProviderHookDeleteResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::HookPreviewInstall(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.preview_hook_install(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderHookPreviewInstallResponse {
                preview: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RefreshDetectedAgentVersions(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.refresh_detected_agent_versions();
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_catalog_refresh".to_string(),
                "Detected Agent versions refreshed from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(
                vibex_core::RemoteProviderRefreshDetectedAgentVersionsResponse { count: value },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListAgentCatalog(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_agent_catalog()?;
            serde_json::to_value(vibex_core::RemoteProviderListAgentCatalogResponse {
                catalog: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListAcpCatalogPresets(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_acp_catalog_presets()?;
            serde_json::to_value(vibex_core::RemoteProviderListAcpCatalogPresetsResponse {
                catalog: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAcpProfileConfig(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.get_acp_profile_config(request.provider_profile_id)?;
            serde_json::to_value(vibex_core::RemoteProviderGetAcpProfileConfigResponse {
                config: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAcpProfileConfig(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.update_acp_profile_config(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "acp_profile_config".to_string(),
                "ACP profile configuration updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderUpdateAcpProfileConfigResponse {
                profile: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PreviewNativeImport(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.preview_native_import(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderPreviewNativeImportResponse {
                preview: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateProfileFromImport(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.create_profile_from_import(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "native_import".to_string(),
                "Provider profile created from a native import by a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderCreateProfileFromImportResponse {
                result: value,
            })
            .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_provider_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_provider_request_part_4(
    state: &RemoteRouterState,
    runtime: &RemoteProviderRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let service = runtime.service();
    match request {
        RemoteProviderRequest::PreviewNativeExport(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.preview_native_export(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderPreviewNativeExportResponse {
                preview: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ApplyNativeExport(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.apply_native_export(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "native_export_apply".to_string(),
                "Native export applied from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderApplyNativeExportResponse {
                result: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RollbackNativeExport(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = service.rollback_native_export(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                "native_export_rollback".to_string(),
                "Native export rolled back from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteProviderRollbackNativeExportResponse {
                result: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListNativeExports(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.list_native_exports(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderListNativeExportsResponse {
                exports: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateAgentModelProviderProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.request.agent_id.as_str().to_string();
            let result = service.create_agent_model_provider_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_profile:{profile_id}"),
                "Agent model provider profile created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderProfileCreateResponse {
                profile,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAgentModelProviderProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.request.provider_profile_id.as_str().to_string();
            let result = service.update_agent_model_provider_profile(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_profile:{profile_id}"),
                "Agent model provider profile updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderProfileUpdateResponse {
                profile,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::MutateAgentModelProviderProfileSecret(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.request.provider_profile_id.as_str().to_string();
            let result = service.update_agent_model_provider_profile_secret_value(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_profile:{profile_id}"),
                "Agent model provider secret updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let response = result?;
            serde_json::to_value(
                vibex_core::RemoteAgentModelProviderProfileSecretMutationResponse { response },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAgentModelProviderProfileSecret(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            // Reading a stored Secret back is a read, so it is authorized like
            // one and leaves no audit line: the editor reveals it, the user
            // asked for it, and nothing about the profile changed.
            let response =
                service.get_agent_model_provider_profile_secret_value(request.request)?;
            serde_json::to_value(
                vibex_core::RemoteAgentModelProviderProfileSecretGetResponse { response },
            )
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAgentConfig(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.as_str().to_string();
            let result = service.update_agent_config(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent:{agent_id}"),
                "Agent configuration updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let agent = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateConfigResponse { agent })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RefreshAgentSnapshot(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let value = service.refresh_agent_snapshot(request.request)?;
            serde_json::to_value(vibex_core::RemoteAgentRefreshAgentSnapshotResponse {
                response: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ProbeAgentRuntimeOptions(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = remote_runtime_catalog(state)?
                .probe_agent_runtime_options(request.request.agent_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentProbeRuntimeOptionsResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DiscoverOwnedModelCatalog(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let models = remote_runtime_catalog(state)?
                .discover_agent_owned_model_catalog(request.agent_id, request.provider_profile_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentOwnedModelCatalogResponse { models })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::InstallManagedAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth.clone(),
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let source = agent_install_source(state)?;
            let result = source.install_managed_agent(agent_id.clone()).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_install".to_string(),
                "Managed Agent installed from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteAgentInstallManagedAgentResponse {
                state: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RollbackManagedAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth.clone(),
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let source = agent_install_source(state)?;
            let result = source.rollback_managed_agent(agent_id.clone()).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_rollback".to_string(),
                "Managed Agent rolled back to the Vibex-verified version from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteAgentRollbackManagedAgentResponse {
                state: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CheckManagedAgentUpdate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth.clone(),
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let source = agent_install_source(state)?;
            let result = source.check_managed_agent_update(agent_id.clone()).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_update_check".to_string(),
                "Managed Agent update checked from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteAgentCheckManagedAgentUpdateResponse {
                state: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UninstallManagedAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth.clone(),
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let source = agent_install_source(state)?;
            let result = source.uninstall_managed_agent(agent_id.clone()).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_uninstall".to_string(),
                "Managed Agent uninstalled from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let value = result?;
            serde_json::to_value(vibex_core::RemoteAgentUninstallManagedAgentResponse {
                state: value,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DeleteAgentAuthCatalog(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth.clone(),
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let source = agent_install_source(state)?;
            let result = source.delete_agent_auth_catalog(agent_id.clone()).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_auth_catalog_delete".to_string(),
                "Agent auth catalog deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteAgentDeleteAgentAuthCatalogResponse {
                deleted: true,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ManagementSnapshot(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_management_snapshot_unavailable",
                    "the Config Center snapshot is not available on this service",
                )
            })?;
            let snapshot = source
                .management_snapshot(
                    request.payload.default_scope,
                    request.payload.refresh_agent_versions,
                )
                .await?;
            serde_json::to_value(vibex_core::RemoteProviderManagementSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ModelCapabilitySuggestion(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_catalog_unavailable",
                    "the model catalogue is not available on this service",
                )
            })?;
            let suggestion = source.model_capability_suggestion(request.request).await?;
            serde_json::to_value(vibex_core::RemoteModelCapabilitySuggestionResponse { suggestion })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CatalogOfferedModels(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_catalog_unavailable",
                    "the model catalogue is not available on this service",
                )
            })?;
            let models = source.catalog_offered_models(request.request).await?;
            serde_json::to_value(vibex_core::RemoteCatalogOfferedModelsResponse { models })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ModelCanonicalIds(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_catalog_unavailable",
                    "the model catalogue is not available on this service",
                )
            })?;
            let models = source.model_canonical_ids(request.request).await?;
            serde_json::to_value(vibex_core::RemoteModelCanonicalIdsResponse { models })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ModelGatewaySnapshot(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let snapshot = source.model_gateway_snapshot().await?;
            serde_json::to_value(vibex_core::RemoteModelGatewaySnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateModelGatewaySettings(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let snapshot = source
                .update_model_gateway_settings(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteModelGatewaySnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::AddModelProviderCredential(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let profile = source
                .add_model_provider_credential(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RemoveModelProviderCredential(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let profile = source
                .remove_model_provider_credential(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetModelGatewayEnabled(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let snapshot = source.set_model_gateway_enabled(request.enabled).await?;
            serde_json::to_value(vibex_core::RemoteModelGatewaySnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_provider_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_provider_request_part_5(
    state: &RemoteRouterState,
    runtime: &RemoteProviderRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let service = runtime.service();
    match request {
        RemoteProviderRequest::SetModelGatewayAgent(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let snapshot = source.set_model_gateway_agent(request.request).await?;
            serde_json::to_value(vibex_core::RemoteModelGatewaySnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListModelGatewayRequests(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let requests = source.model_gateway_requests(request.query).await?;
            serde_json::to_value(vibex_core::RemoteModelGatewayRequestListResponse { requests })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::AnswerModelGatewayFailover(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            // Held only for the prompt's own five-second window, so this call
            // is short even though the request it settles is blocked.
            let answered = source
                .answer_model_gateway_failover(request.prompt_id, request.answer)
                .await?;
            serde_json::to_value(vibex_core::RemoteModelGatewayFailoverAnswerResponse { answered })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ClearModelGatewayRequests(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_model_gateway_unavailable",
                    "the model gateway is not available on this service",
                )
            })?;
            let cleared = source.clear_model_gateway_requests().await?;
            serde_json::to_value(vibex_core::RemoteModelGatewayClearResponse { cleared })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::OperatorStatus(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let status = source.operator_status().await?;
            serde_json::to_value(vibex_core::RemoteOperatorStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateOperatorConfig(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let enabled = request.config.enabled;
            let result = source.update_operator_config(request.config).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "operator_access:config".to_string(),
                if enabled {
                    "Operator Access listener configuration updated (enabled) from a paired device"
                } else {
                    "Operator Access listener configuration updated (disabled) from a paired device"
                },
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let status = result?;
            serde_json::to_value(vibex_core::RemoteOperatorStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListOperatorPrincipals(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let principals = source.list_operator_principals().await?;
            serde_json::to_value(vibex_core::RemoteOperatorPrincipalListResponse { principals })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::IssueOperatorToken(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let label = request.request.display_name.clone();
            let result = source.issue_operator_token(request.request).await;
            let target_id = result
                .as_ref()
                .map(|item| item.principal.principal_id.to_string())
                .unwrap_or_else(|_| label);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("operator_principal:{target_id}"),
                "Operator Access principal token issued from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let issued = result?;
            serde_json::to_value(vibex_core::RemoteOperatorIssuedTokenResponse { issued })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RotateOperatorToken(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let principal_id = request.request.principal_id.clone();
            let result = source.rotate_operator_token(request.request).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("operator_principal:{principal_id}"),
                "Operator Access principal token rotated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let issued = result?;
            serde_json::to_value(vibex_core::RemoteOperatorIssuedTokenResponse { issued })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateOperatorPrincipal(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let principal_id = request.request.principal_id.clone();
            let result = source.update_operator_principal(request.request).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("operator_principal:{principal_id}"),
                "Operator Access principal updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let principal = result?;
            serde_json::to_value(vibex_core::RemoteOperatorPrincipalResponse { principal })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RevokeOperatorPrincipal(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let principal_id = request.principal_id.clone();
            let result = source.revoke_operator_principal(request.principal_id).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("operator_principal:{principal_id}"),
                "Operator Access principal revoked from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let principal = result?;
            serde_json::to_value(vibex_core::RemoteOperatorRevokePrincipalResponse {
                revoked: true,
                principal,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DeleteOperatorPrincipal(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let principal_id = request.principal_id.clone();
            let result = source.delete_operator_principal(request.principal_id).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("operator_principal:{principal_id}"),
                "Operator Access principal deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let principal = result?;
            serde_json::to_value(vibex_core::RemoteOperatorDeletePrincipalResponse {
                deleted: true,
                principal,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RevealOperatorTokenSecret(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let token = source
                .reveal_operator_token_secret(request.principal_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteOperatorRevealTokenSecretResponse { token })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListOperatorAudit(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.management_snapshot.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_operator_unavailable",
                    "operator access management is not available on this service",
                )
            })?;
            let records = source.list_operator_audit(request.request).await?;
            serde_json::to_value(vibex_core::RemoteOperatorAuditListResponse { records })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::MutateProviderCredentialSecret(request) => {
            let (proof, request) = request.into_request();
            let auth = authorize_provider_action(
                runtime,
                proof,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.model_provider_profile_id.clone();
            let cleared = request.clear;
            let result = service.mutate_provider_credential_secret(request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("model_provider_secret:{profile_id}"),
                if cleared {
                    "Provider credential Secret cleared from a paired device"
                } else {
                    "Provider credential Secret replaced from a paired device"
                },
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let profile = result?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileResponse { profile })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetProviderCredentialSecret(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            // A reveal is a read, not a mutation: the user asked for the value
            // and nothing about the Provider changes, so no audit line is
            // written. The Agent-profile Secret read follows the same policy.
            let response = service.get_model_provider_credential_secret(request.request)?;
            serde_json::to_value(vibex_core::RemoteProviderCredentialSecretGetResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetAgentModelProviderDefault(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.set_agent_model_provider_default(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_provider_default:{agent_id}"),
                "Agent default model provider selected from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let selection = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderDefaultResponse { selection })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAgentModelSourceDefault(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let default_source = service.get_agent_model_source_default(request.request)?;
            serde_json::to_value(vibex_core::RemoteAgentModelSourceDefaultResponse {
                default_source,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetAgentModelSourceDefault(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.set_agent_model_source_default(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_source_default:{agent_id}"),
                "Agent default model source selected from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let default_source = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelSourceDefaultResponse {
                default_source,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ClearAgentModelSourceDefault(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = service.clear_agent_model_source_default(request.request);
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_source_default:{agent_id}"),
                "Agent default model source cleared from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let cleared = result?;
            serde_json::to_value(vibex_core::RemoteClearAgentModelSourceDefaultResponse { cleared })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::FetchModelProviderProfileModels(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let response = run_provider_blocking(move || {
                service.fetch_model_provider_profile_models(request.request)
            })
            .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderFetchModelsResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TestModelProviderProfile(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result =
                run_provider_blocking(move || service.test_model_provider_profile(request.request))
                    .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderTestResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TestModelProviderCredential(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = run_provider_blocking(move || {
                service.test_model_provider_credential(request.request)
            })
            .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderKeyTestResponse { result })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_provider_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_provider_request_part_6(
    state: &RemoteRouterState,
    runtime: &RemoteProviderRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteProviderRequest,
) -> VibexResult<serde_json::Value> {
    let management_source = || {
        state.management_snapshot.as_ref().ok_or_else(|| {
            VibexError::capability(
                "remote_management_unavailable",
                "remote management APIs are not available on this service",
            )
        })
    };
    match request {
        RemoteProviderRequest::DeleteModelProviderProfile(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let profile_id = request.profile_id.clone();
            let result = management_source()?
                .delete_model_provider_profile(request.profile_id)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("model_provider:{profile_id}"),
                "Shared model Provider profile deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let deleted = result?;
            serde_json::to_value(vibex_core::RemoteModelProviderProfileDeleteResponse { deleted })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ModelGatewayInflight(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let inflight = management_source()?.model_gateway_inflight().await?;
            serde_json::to_value(vibex_core::RemoteModelGatewayInflightResponse { inflight })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListModelRoutes(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let routes = management_source()?.list_model_routes().await?;
            serde_json::to_value(vibex_core::RemoteModelRouteListResponse { routes })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListAllAgentModelRouteBindings(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let bindings = management_source()?
                .list_all_agent_model_route_bindings()
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentModelRouteBindingListResponse { bindings })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateModelRoute(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let route_id = request.route.id.clone();
            let result = management_source()?.create_model_route(request.route).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("model_route:{route_id}"),
                "Model route created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let route = result?;
            serde_json::to_value(vibex_core::RemoteModelRouteResponse { route })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateModelRoute(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let route_id = request.request.route.id.clone();
            let result = management_source()?
                .update_model_route(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("model_route:{route_id}"),
                "Model route updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let route = result?;
            serde_json::to_value(vibex_core::RemoteModelRouteResponse { route })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DeleteModelRoute(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let route_id = request.request.model_route_id.clone();
            let result = management_source()?
                .delete_model_route(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("model_route:{route_id}"),
                "Model route deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let deleted = result?;
            serde_json::to_value(vibex_core::RemoteModelRouteDeleteResponse { deleted })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::BindAgentModelRoute(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = management_source()?
                .bind_agent_model_route(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_route:{agent_id}"),
                "Model route bound to Agent from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let binding = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelRouteBindResponse { binding })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UnbindAgentModelRoute(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = management_source()?
                .unbind_agent_model_route(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_route:{agent_id}"),
                "Model route unbound from Agent from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let removed = result?;
            serde_json::to_value(vibex_core::RemoteAgentModelRouteUnbindResponse { removed })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetAgentDefaultModelRoute(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.request.agent_id.clone();
            let result = management_source()?
                .set_agent_default_model_route(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_model_route:{agent_id}"),
                "Default model route updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteAgentModelRouteDefaultResponse { updated: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ModelCatalogStatus(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let status = management_source()?.model_catalog_status().await?;
            serde_json::to_value(vibex_core::RemoteModelCatalogStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RefreshModelCatalog(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let status = management_source()?.refresh_model_catalog().await?;
            serde_json::to_value(vibex_core::RemoteModelCatalogStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TestModelProviderProxy(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = management_source()?
                .test_model_provider_proxy(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderTestResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ProbeModelProviderEndpoints(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let response = management_source()?
                .probe_model_provider_endpoints(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteModelProviderEndpointProbeResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAgentModelProviderProfileDetail(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let profile = management_source()?
                .get_agent_model_provider_profile_detail(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentModelProviderProfileDetailResponse {
                profile,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::HelperComplete(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let completion = management_source()?
                .helper_complete(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteHelperCompleteResponse { completion })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SpeechStatus(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let status = management_source()?.speech_status().await?;
            serde_json::to_value(vibex_core::RemoteSpeechStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::PrepareSpeech(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let ready = management_source()?.prepare_speech().await?;
            serde_json::to_value(vibex_core::RemotePrepareSpeechResponse { ready })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TranscribeAudio(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = management_source()?
                .transcribe_audio(request.request)
                .await?;
            serde_json::to_value(vibex_core::RemoteTranscribeAudioResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RelayStatus(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let status = management_source()?.relay_status().await?;
            serde_json::to_value(vibex_core::RemoteRelayStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListImChannels(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let channels = management_source()?.list_im_channels().await?;
            serde_json::to_value(vibex_core::RemoteImChannelListResponse { channels })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateImChannel(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = management_source()?.create_im_channel(request.draft).await;
            audit_provider_mutation(
                runtime,
                &auth,
                "im_channel".to_string(),
                "IM channel created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let channel = result?;
            serde_json::to_value(vibex_core::RemoteImChannelResponse { channel })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetImChannelEnabled(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .set_im_channel_enabled(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel enabled state updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let channel = result?;
            serde_json::to_value(vibex_core::RemoteImChannelResponse { channel })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetImChannelBotToken(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .set_im_channel_bot_token(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel bot token updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteImChannelAckResponse { ok: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetImChannelAppSecret(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .set_im_channel_app_secret(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel app secret updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteImChannelAckResponse { ok: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DeleteImChannel(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.channel_id.clone();
            let result = management_source()?
                .delete_im_channel(request.channel_id)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel deleted from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteImChannelAckResponse { ok: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetImChannelDefaultSession(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .set_im_channel_default_session(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel default session updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let channel = result?;
            serde_json::to_value(vibex_core::RemoteImChannelResponse { channel })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetImChannelEventFilter(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .set_im_channel_event_filter(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel event filter updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let channel = result?;
            serde_json::to_value(vibex_core::RemoteImChannelResponse { channel })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetImChannelLocale(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .set_im_channel_locale(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel locale updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let channel = result?;
            serde_json::to_value(vibex_core::RemoteImChannelResponse { channel })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TestImChannel(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let report = management_source()?
                .test_im_channel(request.channel_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteImChannelTestResponse { report })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateImPairingCode(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let channel_id = request.request.channel_id.clone();
            let result = management_source()?
                .create_im_pairing_code(request.request)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_channel:{channel_id}"),
                "IM channel pairing code created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let pairing = result?;
            serde_json::to_value(vibex_core::RemoteImPairingCodeResponse { pairing })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListImPrincipals(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let principals = management_source()?
                .list_im_principals(request.channel_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteImPrincipalListResponse { principals })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RevokeImPrincipal(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let principal_id = request.principal_id.clone();
            let result = management_source()?
                .revoke_im_principal(request.principal_id)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_principal:{principal_id}"),
                "IM principal revoked from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteImChannelAckResponse { ok: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListImBindings(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let bindings = management_source()?
                .list_im_bindings(request.channel_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteImBindingListResponse { bindings })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RevokeImBinding(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let binding_id = request.binding_id.clone();
            let result = management_source()?
                .revoke_im_binding(request.binding_id)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("im_binding:{binding_id}"),
                "IM binding revoked from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteImChannelAckResponse { ok: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListComputeWorkers(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadDeviceManagement,
                Some(request_id),
                correlation_id,
            )?;
            let workers = management_source()?
                .list_compute_workers(request.refresh_statuses)
                .await?;
            serde_json::to_value(vibex_core::RemoteComputeWorkersListResponse { workers })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ListComputeJobs(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadDeviceManagement,
                Some(request_id),
                correlation_id,
            )?;
            let jobs = management_source()?
                .list_compute_jobs(request.limit)
                .await?;
            serde_json::to_value(vibex_core::RemoteComputeJobsListResponse { jobs })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetComputeWorkerEnabled(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateDeviceManagement,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let device_id = request.device_id.clone();
            let enabled = request.enabled;
            let result = management_source()?
                .set_compute_worker_enabled(request.device_id, enabled)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("compute_worker:{device_id}"),
                if enabled {
                    "Compute worker enabled from a paired device"
                } else {
                    "Compute worker disabled from a paired device"
                },
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteImChannelAckResponse { ok: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CancelComputeJob(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateDeviceManagement,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let job_id = request.job_id.clone();
            let result = management_source()?
                .cancel_compute_job(request.job_id, request.reason)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("compute_job:{job_id}"),
                "Compute job cancel requested from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let job = result?;
            serde_json::to_value(vibex_core::RemoteComputeJobCancelResponse { job })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CreateComputeWorkerPairingCode(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateDeviceManagement,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = management_source()?
                .create_compute_worker_pairing_code(request.ttl_ms)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                "compute_worker_pairing".to_string(),
                "Compute worker pairing code created from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteComputeWorkerPairingCodeResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetStorageUsage(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let usage = management_source()?.storage_usage().await?;
            serde_json::to_value(vibex_core::RemoteStorageUsageResponse { usage })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::ClearStorage(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let kind = request.kind;
            let result = management_source()?.clear_storage(kind).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("storage:{kind:?}"),
                "Runtime storage cleanup requested from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let report = result?;
            serde_json::to_value(vibex_core::RemoteStorageClearResponse { report })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetNetworkProxy(request) => {
            // Proxy URLs may hold embedded credentials; require mutation-grade
            // provider permission and never expose under read-only scopes.
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let config = management_source()?.get_network_proxy().await?;
            serde_json::to_value(vibex_core::RemoteNetworkProxyResponse { config })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetNetworkProxy(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let mode = request.config.mode;
            let result = management_source()?.set_network_proxy(request.config).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("network_proxy:{mode:?}"),
                "Runtime network proxy updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let config = result?;
            serde_json::to_value(vibex_core::RemoteNetworkProxyResponse { config })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::TestNetworkProxy(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let result = management_source()?
                .test_network_proxy(request.config)
                .await?;
            serde_json::to_value(vibex_core::RemoteNetworkProxyTestResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAgentUpdateSnapshot(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = management_source()?.agent_update_snapshot().await?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::GetAgentUpdateSettings(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let settings = management_source()?.agent_update_settings().await?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSettingsResponse { settings })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SetAgentUpdateSettings(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = management_source()?
                .set_agent_update_settings(request.settings)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_updates:settings".to_string(),
                "Managed Agent update settings updated from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let settings = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSettingsResponse { settings })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CheckAllAgentUpdates(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = management_source()?
                .check_all_agent_updates(request.reason)
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAllAgents(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = management_source()?.update_all_agents().await;
            audit_provider_mutation(
                runtime,
                &auth,
                "agent_updates:all".to_string(),
                "Update all managed Agents requested from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::UpdateAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let result = management_source()?.update_agent(request.agent_id).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_updates:{agent_id}"),
                "Managed Agent update requested from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::RollbackAgent(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let result = management_source()?.rollback_agent(request.agent_id).await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_updates:{agent_id}"),
                "Managed Agent rollback requested from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::SkipAgentVersion(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let result = management_source()?
                .skip_agent_version(request.agent_id, request.version)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_updates:{agent_id}"),
                "Managed Agent version skipped from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::CancelPendingAgentUpdate(request) => {
            let auth = authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let agent_id = request.agent_id.clone();
            let result = management_source()?
                .cancel_pending_agent_update(request.agent_id)
                .await;
            audit_provider_mutation(
                runtime,
                &auth,
                format!("agent_updates:{agent_id}"),
                "Pending managed Agent update cancelled from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = result?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteProviderRequest::DismissCompletedAgentUpdates(request) => {
            authorize_provider_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateProviderSettings,
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = management_source()?
                .dismiss_completed_agent_updates()
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_provider_request routed an unexpected variant"),
    }
}

fn remote_runtime_probe_source(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteAgentRuntimeProbeSource>> {
    state.runtime_probes.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_runtime_probe_unavailable",
            "Agent runtime probe execution is not available on this service",
        )
    })
}

/// Answers `ListSessionsSince` from the catalogue log.
///
/// The plan's revision is read before the catalogue, so the rows returned are
/// at least as new as the revision the client stores. A delta that names no
/// session does not touch the database at all.
async fn sessions_since(
    manager: &AgentManager,
    catalog: &RemoteCatalogLog,
    catalog_epoch: Option<u64>,
    since_revision: Option<u64>,
) -> VibexResult<vibex_core::RemoteAgentSessionsSinceResponse> {
    match catalog.plan(catalog_epoch, since_revision) {
        CatalogDeltaPlan::Full { revision } => Ok(vibex_core::RemoteAgentSessionsSinceResponse {
            catalog_epoch: catalog.epoch(),
            revision,
            full: true,
            upserted: manager.list_root_sessions(false).await?,
            removed: Vec::new(),
            sidebar_changed: true,
            workspaces_changed: true,
        }),
        CatalogDeltaPlan::Delta {
            revision,
            session_ids,
            sidebar_changed,
            workspaces_changed,
        } => {
            let (upserted, removed) = if session_ids.is_empty() {
                (Vec::new(), Vec::new())
            } else {
                // The same rows `ListSessions { include_archived: false }`
                // returns, so a changed id that is not among them has left the
                // catalogue: deleted, archived, or now a delegated child.
                let roots = manager.list_root_sessions(false).await?;
                let wanted = session_ids
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>();
                let upserted = roots
                    .into_iter()
                    .filter(|session| wanted.contains(&session.id))
                    .collect::<Vec<_>>();
                let removed = session_ids
                    .into_iter()
                    .filter(|id| !upserted.iter().any(|session| &session.id == id))
                    .collect();
                (upserted, removed)
            };
            Ok(vibex_core::RemoteAgentSessionsSinceResponse {
                catalog_epoch: catalog.epoch(),
                revision,
                full: false,
                upserted,
                removed,
                sidebar_changed,
                workspaces_changed,
            })
        }
    }
}

async fn dispatch_agent_request(
    state: &RemoteRouterState,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteAgentRequest,
) -> VibexResult<serde_json::Value> {
    let manager = state.agent_manager.as_ref().cloned().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_sessions_unavailable",
            "remote Agent sessions are not available on this service",
        )
    })?;

    match request {
        request @ (RemoteAgentRequest::GetTeamSnapshot(..)
        | RemoteAgentRequest::GetSessionTree(..)
        | RemoteAgentRequest::SendMessageWithMentions(..)
        | RemoteAgentRequest::SetSessionAccess(..)
        | RemoteAgentRequest::ControlGoal(..)
        | RemoteAgentRequest::DelegateSession(..)
        | RemoteAgentRequest::ControlTeamTask(..)
        | RemoteAgentRequest::PresentTeam(..)
        | RemoteAgentRequest::AcknowledgeTeamEvents(..)
        | RemoteAgentRequest::BotRpc(..)
        | RemoteAgentRequest::ForgeRpc(..)
        | RemoteAgentRequest::PluginRpc(..)
        | RemoteAgentRequest::ListSessions(..)
        | RemoteAgentRequest::ListSessionsSince(..)
        | RemoteAgentRequest::ListArchivedSessions(..)
        | RemoteAgentRequest::GetSession(..)
        | RemoteAgentRequest::CreateSession(..)
        | RemoteAgentRequest::CreateTerminalSession(..)
        | RemoteAgentRequest::ForkSession(..)
        | RemoteAgentRequest::ExportSessionCloneBundle(..)
        | RemoteAgentRequest::ImportSessionCloneBundle(..)
        | RemoteAgentRequest::UploadSessionCloneArtifactChunk(..)) => {
            Box::pin(dispatch_agent_request_part_1(
                state,
                manager,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteAgentRequest::DownloadSessionCloneArtifactChunk(..)
        | RemoteAgentRequest::RenameSession(..)
        | RemoteAgentRequest::UnarchiveSession(..)
        | RemoteAgentRequest::RestartTerminalSession(..)
        | RemoteAgentRequest::ArchiveSession(..)
        | RemoteAgentRequest::DeleteSession(..)
        | RemoteAgentRequest::FetchTimeline(..)
        | RemoteAgentRequest::FetchTimelineItem(..)
        | RemoteAgentRequest::FetchTurnIndex(..)
        | RemoteAgentRequest::GetTimelineDisplaySettings(..)
        | RemoteAgentRequest::SetTimelineDisplaySettings(..)
        | RemoteAgentRequest::GetComposerDraft(..)
        | RemoteAgentRequest::SetComposerDraft(..)
        | RemoteAgentRequest::GetAgentToolPreferences(..)
        | RemoteAgentRequest::SetAgentToolEnabled(..)
        | RemoteAgentRequest::ScanLocalHistory(..)
        | RemoteAgentRequest::ImportLocalHistory(..)
        | RemoteAgentRequest::SearchSessions(..)
        | RemoteAgentRequest::StageAttachment(..)
        | RemoteAgentRequest::ResolveOpaqueLocator(..)
        | RemoteAgentRequest::ListRuntimeOptions(..)
        | RemoteAgentRequest::ListAuthContexts(..)
        | RemoteAgentRequest::EnsureDefaultAuthContext(..)
        | RemoteAgentRequest::RefreshAuthMethods(..)
        | RemoteAgentRequest::AuthenticateAgent(..)
        | RemoteAgentRequest::CancelAuthentication(..)
        | RemoteAgentRequest::LogoutAgent(..)
        | RemoteAgentRequest::DiscoverCommands(..)
        | RemoteAgentRequest::ExecuteCommand(..)) => {
            Box::pin(dispatch_agent_request_part_2(
                state,
                manager,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteAgentRequest::UpdateAuthEnvironment(..)
        | RemoteAgentRequest::ListAuthMethods(..)
        | RemoteAgentRequest::AuthenticateContext(..)
        | RemoteAgentRequest::GetAuthenticationOperation(..)
        | RemoteAgentRequest::ForwardAuthCallback(..)
        | RemoteAgentRequest::CancelContextAuthentication(..)
        | RemoteAgentRequest::VerifyAuthContext(..)
        | RemoteAgentRequest::RefreshAuthModels(..)
        | RemoteAgentRequest::PreviewAuthLogout(..)
        | RemoteAgentRequest::LogoutAuthContext(..)
        | RemoteAgentRequest::GetRuntimeSelection(..)
        | RemoteAgentRequest::SetDesiredRuntime(..)
        | RemoteAgentRequest::CancelRuntimeSwitch(..)
        | RemoteAgentRequest::GetRuntimeSnapshot(..)
        | RemoteAgentRequest::GetSessionTokenUsage(..)
        | RemoteAgentRequest::GetSessionTurnTokenUsage(..)
        | RemoteAgentRequest::UsageStatistics(..)
        | RemoteAgentRequest::GetSubscriptionQuota(..)
        | RemoteAgentRequest::ListSubscriptionQuotas(..)
        | RemoteAgentRequest::GetRuntimeProcessSnapshot(..)
        | RemoteAgentRequest::GetRuntimeEvents(..)
        | RemoteAgentRequest::AttachRuntime(..)) => {
            Box::pin(dispatch_agent_request_part_3(
                state,
                manager,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteAgentRequest::DetachRuntime(..)
        | RemoteAgentRequest::GetSidebarOrganization(..)
        | RemoteAgentRequest::MutateSidebarOrganization(..)
        | RemoteAgentRequest::GetMessageSubmission(..)
        | RemoteAgentRequest::ReplaceUserMessage(..)
        | RemoteAgentRequest::SendMessage(..)
        | RemoteAgentRequest::NativeSteeringSupported(..)
        | RemoteAgentRequest::SteerMessage(..)
        | RemoteAgentRequest::ContinueTurn(..)
        | RemoteAgentRequest::Interrupt(..)
        | RemoteAgentRequest::ResolvePermission(..)
        | RemoteAgentRequest::ResolveElicitation(..)
        | RemoteAgentRequest::SubmitUiSurface(..)
        | RemoteAgentRequest::DismissUiSurface(..)
        | RemoteAgentRequest::ReadUiSurfaceHtml(..)
        | RemoteAgentRequest::ReadUiSurfaceSnapshot(..)
        | RemoteAgentRequest::SetUiSurfacePinned(..)
        | RemoteAgentRequest::ProxyMcpAppBridge(..)
        | RemoteAgentRequest::CatchUp(..)) => {
            Box::pin(dispatch_agent_request_part_4(
                state,
                manager,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
    }
}

#[inline(never)]
async fn dispatch_agent_request_part_1(
    state: &RemoteRouterState,
    manager: Arc<AgentManager>,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteAgentRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteAgentRequest::GetTeamSnapshot(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service.team_snapshot(request.request).await;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetSessionTree(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service.session_tree(request.request).await;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SendMessageWithMentions(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .send_message_with_mentions(
                    request.request,
                    format!("human:device:{}", auth.device_id),
                )
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "team",
                "Team request from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SetSessionAccess(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .set_session_access(
                    request.request,
                    request.idempotency_key,
                    format!("human:device:{}", auth.device_id),
                )
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "team",
                "Team request from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ControlGoal(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.control_goal(request.request).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "goal",
                "Goal control from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::DelegateSession(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .delegate_session(
                    request.request,
                    request.idempotency_key,
                    format!("human:device:{}", auth.device_id),
                )
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "team",
                "Team request from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ControlTeamTask(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .control_team_task(
                    request.request,
                    request.idempotency_key,
                    format!("human:device:{}", auth.device_id),
                )
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "team",
                "Team request from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::PresentTeam(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .present_team(
                    request.request,
                    request.idempotency_key,
                    format!("human:device:{}", auth.device_id),
                )
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "team",
                "Team request from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::AcknowledgeTeamEvents(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.team_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "agent_team_unavailable",
                    "Team capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .acknowledge_team_events(
                    request.request,
                    format!("human:device:{}", auth.device_id),
                )
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "team",
                "Team request from a paired device",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(result?).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::BotRpc(mut request) => {
            let is_mutation = request.request.is_mutation();
            let is_peer_action = request.request.is_peer_federation_action();
            let is_cloud_approval_resolution = matches!(
                request.request,
                vibex_core::RemoteBotAction::ResolveCloudAssistantApproval(..)
                    | vibex_core::RemoteBotAction::ResolveCloudAssistantHandoffConsent(..)
            );
            let action_class = if is_peer_action {
                RemoteActionClass::PeerBotCollaborate
            } else if is_cloud_approval_resolution {
                RemoteActionClass::ResolvePermission
            } else if is_mutation {
                RemoteActionClass::MutateAgentSession
            } else {
                RemoteActionClass::ReadAgentSession
            };
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let is_peer_scoped = auth.device_role == RemoteDeviceRole::PeerInstance
                || auth.permission_level == RemoteDevicePermissionLevel::PeerBotOnly;
            if is_peer_scoped && !is_peer_action {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    "remote_permission_denied",
                    "peer instances may only invoke federated Bot actions via BotRpc",
                ));
            }
            let verified_origin = if is_peer_action || is_peer_scoped {
                Some(resolve_verified_peer_origin(&manager, &auth))
            } else {
                None
            };
            if is_peer_action && let Some(origin) = verified_origin.as_deref() {
                stamp_verified_peer_origin(&mut request.request, origin);
            }
            let service = state.bot_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "bot_service_unavailable",
                    "Bot capabilities are unavailable on this runtime",
                )
            })?;
            let actor_label = if is_peer_scoped || is_peer_action {
                let origin = verified_origin
                    .as_deref()
                    .unwrap_or_else(|| auth.device_id.as_str());
                if auth.permission_level == RemoteDevicePermissionLevel::PeerBotOnly {
                    format!("peer:colleague:{origin}")
                } else {
                    format!("peer:origin:{origin}")
                }
            } else {
                format!("human:device:{}", auth.device_id)
            };
            let result = service
                .execute_bot_action(request.request, actor_label)
                .await;
            if is_mutation {
                audit_agent_mutation(
                    &manager,
                    Some(auth.device_id),
                    RemoteAuditTargetKind::AgentSession,
                    "bot",
                    if is_peer_scoped {
                        "Federated Bot request from a paired peer instance"
                    } else {
                        "Bot request from a paired device"
                    },
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteAgentRequest::ForgeRpc(request) => {
            let is_mutation = request.request.is_mutation();
            let action_class = if is_mutation {
                RemoteActionClass::MutateAgentSession
            } else {
                RemoteActionClass::ReadAgentSession
            };
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let service = state.forge_service.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "forge_service_unavailable",
                    "Repo Hub capabilities are unavailable on this runtime",
                )
            })?;
            let result = service
                .execute_forge_action(request.request, format!("human:device:{}", auth.device_id))
                .await;
            if is_mutation {
                audit_agent_mutation(
                    &manager,
                    Some(auth.device_id),
                    RemoteAuditTargetKind::AgentSession,
                    "forge",
                    "Forge request from a paired device",
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteAgentRequest::PluginRpc(request) => {
            let is_mutation = request.request.is_mutation();
            let action_class = if is_mutation {
                RemoteActionClass::MutateProviderSettings
            } else {
                RemoteActionClass::ReadProviderSettings
            };
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let change_hint = plugin::PluginChangeHint::for_action(&request.request);
            let db_path = manager.database_path().to_path_buf();
            let result = plugin::execute_plugin_action(
                state.plugin_home_dir.clone(),
                db_path,
                request.request,
            )
            .await;
            if is_mutation {
                audit_agent_mutation(
                    &manager,
                    Some(auth.device_id),
                    RemoteAuditTargetKind::ProviderSettings,
                    "plugin",
                    "Plugin request from a paired device",
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            if let Ok(ref value) = result
                && let Some(event) = change_hint.into_event(value)
                && let Some(observer) = state.plugin_change_observer.as_ref()
            {
                observer.on_plugin_changed(event);
            }
            result
        }

        RemoteAgentRequest::ListSessions(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let sessions = manager
                .list_root_sessions(request.include_archived.unwrap_or(false))
                .await?;
            let mut summaries = Vec::with_capacity(sessions.len());
            // Every preview spends one shared budget, so a catalogue of many
            // long sessions cannot add up to tens of MB. A session past it gets
            // the explicitly omitted preview a `timeline_limit` of 0 asks for.
            let mut preview_budget = vibex_core::REMOTE_SESSION_LIST_PREVIEW_MAX_BYTES as usize;
            for session in sessions {
                let limit = if preview_budget == 0 {
                    Some(0)
                } else {
                    request.timeline_limit
                };
                let latest_timeline = session_timeline_preview(
                    &manager,
                    &session.id,
                    limit,
                    u32::try_from(preview_budget).ok(),
                )
                .await?;
                preview_budget =
                    preview_budget.saturating_sub(timeline_items_bytes(&latest_timeline.items));
                summaries.push(vibex_core::AgentSessionSummary {
                    session,
                    latest_timeline,
                });
            }
            serde_json::to_value(RemoteAgentSessionListResponse {
                sessions: summaries,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ListSessionsSince(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let response = sessions_since(
                &manager,
                &state.catalog,
                request.catalog_epoch,
                request.since_revision,
            )
            .await?;
            serde_json::to_value(response).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ListArchivedSessions(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let page = manager
                .list_archived_sessions_page(
                    (request.limit as usize).min(vibex_core::MAX_ARCHIVED_SESSION_PAGE_SIZE),
                    request.offset as usize,
                )
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentArchivedSessionListResponse {
                sessions: page.sessions,
                total_count: Some(page.total_count as u64),
                has_more: page.has_more,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetSession(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let session = manager.get_session(&request.session_id).await?;
            let latest_timeline =
                session_timeline_preview(&manager, &session.id, request.timeline_limit, None)
                    .await?;
            serde_json::to_value(RemoteAgentSessionDetailResponse {
                session,
                latest_timeline,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::CreateSession(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = match published_agent_session_request(&manager, request.request) {
                Ok(request) => manager.create_session(request).await,
                Err(error) => Err(error),
            };
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "create",
                "Agent session creation",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let session = result?;
            serde_json::to_value(RemoteAgentCreateSessionResponse { session })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::CreateTerminalSession(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = match published_terminal_session_request(&manager, request.request) {
                Ok(request) => manager.create_terminal_session(request).await,
                Err(error) => Err(error),
            };
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                "create",
                "Agent terminal session creation",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let session = result?;
            serde_json::to_value(RemoteAgentCreateTerminalSessionResponse { session })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ForkSession(request) => {
            let target_id = request.request.source_session_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.fork_session(request.request).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent session fork",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let session = result?;
            serde_json::to_value(RemoteAgentForkSessionResponse { session })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ExportSessionCloneBundle(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let bundle = manager.export_session_clone_bundle(request.request).await?;
            serde_json::to_value(RemoteAgentExportSessionCloneBundleResponse { bundle })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ImportSessionCloneBundle(request) => {
            let session_count = request.request.sessions.len();
            let target_id = format!("clone-import:{session_count}");
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.import_session_clone_bundle(request.request).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent session clone import",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(RemoteAgentImportSessionCloneBundleResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::UploadSessionCloneArtifactChunk(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let response = manager
                .upload_session_clone_artifact_chunk(request.request)
                .await?;
            serde_json::to_value(RemoteAgentUploadSessionCloneArtifactChunkResponse { response })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_agent_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_agent_request_part_2(
    state: &RemoteRouterState,
    manager: Arc<AgentManager>,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteAgentRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteAgentRequest::DownloadSessionCloneArtifactChunk(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let response = manager
                .download_session_clone_artifact_chunk(request.request)
                .await?;
            serde_json::to_value(RemoteAgentDownloadSessionCloneArtifactChunkResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::RenameSession(request) => {
            let target_id = request.request.session_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.rename_session(request.request).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent session rename",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let session = result?;
            serde_json::to_value(RemoteAgentRenameSessionResponse { session })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::UnarchiveSession(request) => {
            let target_id = request.session_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.unarchive_session(&request.session_id).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent session unarchive",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let session = result?;
            serde_json::to_value(RemoteAgentUnarchiveSessionResponse { session })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::RestartTerminalSession(request) => {
            let target_id = request.session_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.restart_terminal_session(&request.session_id).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent terminal session restart",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let session = result?;
            serde_json::to_value(RemoteAgentRestartTerminalSessionResponse { session })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ArchiveSession(request) => {
            let target_id = request.session_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.archive_session(&request.session_id).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent session archive",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(RemoteAgentSessionActionResponse { completed: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::DeleteSession(request) => {
            let target_id = request.session_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.delete_session(&request.session_id).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                target_id,
                "Agent session deletion",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(RemoteAgentSessionActionResponse { completed: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::FetchTimeline(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let page = manager.fetch_timeline_remote(request.request).await?;
            serde_json::to_value(RemoteAgentTimelineFetchResponse { page })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::FetchTimelineItem(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let mut item = manager.fetch_timeline_item(request.request).await?;
            let workspace_root = if needs_remote_tool_image_workspace_root(&item) {
                manager
                    .get_session(&item.session_id)
                    .await
                    .ok()
                    .map(|session| session.workspace_root)
            } else {
                None
            };
            inline_remote_timeline_item_image_attachments(&mut item, workspace_root.as_deref())
                .await;
            serde_json::to_value(RemoteAgentTimelineItemFetchResponse { item })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::FetchTurnIndex(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let index = manager.fetch_turn_index(request.request).await?;
            serde_json::to_value(RemoteAgentTurnIndexFetchResponse { index })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetTimelineDisplaySettings(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let settings = remote_timeline_display_settings(state)?
                .timeline_display_settings()
                .await?;
            serde_json::to_value(RemoteAgentTimelineDisplaySettingsResponse { settings })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SetTimelineDisplaySettings(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let settings = remote_timeline_display_settings(state)?
                .set_timeline_display_settings(request.settings)
                .await?;
            serde_json::to_value(RemoteAgentTimelineDisplaySettingsResponse { settings })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetComposerDraft(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let draft = remote_composer_drafts(state)?
                .composer_draft(&request.session_id)
                .await?;
            serde_json::to_value(RemoteAgentComposerDraftResponse { draft })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SetComposerDraft(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            remote_composer_drafts(state)?
                .set_composer_draft(&request.session_id, request.draft.clone())
                .await?;
            serde_json::to_value(RemoteAgentComposerDraftResponse {
                draft: request.draft,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetAgentToolPreferences(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let preferences = manager.agent_tool_preferences();
            serde_json::to_value(vibex_core::RemoteAgentToolPreferencesResponse { preferences })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SetAgentToolEnabled(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            manager.set_agent_tool_enabled(
                request.request.agent_id.as_str(),
                request.request.tool,
                request.request.enabled,
            );
            let preferences = manager.agent_tool_preferences();
            serde_json::to_value(vibex_core::RemoteAgentToolPreferencesResponse { preferences })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ScanLocalHistory(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let result = manager.scan_local_history().await?;
            serde_json::to_value(vibex_core::RemoteAgentScanLocalHistoryResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ImportLocalHistory(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let result = manager.import_local_history(request.selections).await?;
            if !result.sessions.is_empty() {
                state.catalog.record(
                    result
                        .sessions
                        .iter()
                        .map(|s| CatalogChangeKind::SessionUpserted(s.id.clone()))
                        .chain([CatalogChangeKind::Workspaces]),
                );
            }
            serde_json::to_value(vibex_core::RemoteAgentImportLocalHistoryResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SearchSessions(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let hits = search_sessions_in_database_with_pool(
                manager.database_pool(),
                &request.query,
                request.limit.unwrap_or(40),
            )?;
            serde_json::to_value(vibex_core::RemoteAgentSearchSessionsResponse { hits })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::StageAttachment(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let outcome = stage_remote_attachment_chunk(
                manager.database_path(),
                &request.upload_id,
                &request.filename,
                request.offset,
                request.total_bytes,
                &request.bytes_base64,
            );
            if request.offset == 0 {
                audit_agent_mutation(
                    &manager,
                    Some(auth.device_id),
                    RemoteAuditTargetKind::AgentSession,
                    request.upload_id,
                    "Remote session attachment upload",
                    outcome.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            let response = outcome?;
            serde_json::to_value(response).map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ResolveOpaqueLocator(request) => {
            authorize_agent_action(
                &manager,
                request.auth.clone(),
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let resolution =
                resolve_opaque_locator(&manager, request.notification_id, request.opaque_locator)
                    .await?;
            serde_json::to_value(RemoteAgentDeepLinkResolveResponse { resolution })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ListRuntimeOptions(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let mut catalog = remote_runtime_catalog(state)?
                .list_runtime_options()
                .await?;
            if !request.supports_agent_account_auth {
                catalog
                    .auth_sources
                    .retain(|source| source.source.provider_profile_id().is_some());
                catalog
                    .options
                    .retain(|option| option.selection.auth_source.provider_profile_id().is_some());
            }
            serde_json::to_value(RemoteAgentRuntimeOptionsResponse { catalog })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ListAuthContexts(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let contexts = remote_agent_auth_contexts(state)?
                .list_auth_contexts()
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentAuthContextListResponse { contexts })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::EnsureDefaultAuthContext(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.agent_auth_contexts.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_agent_account_auth_unavailable",
                    "Agent account authentication is not available on this service",
                )
            })?;
            let context = source
                .ensure_default_auth_context(request.agent_id.clone())
                .await?;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                request.agent_id.as_str(),
                "Agent auth context ensured",
                true,
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(vibex_core::RemoteAgentEnsureDefaultAuthContextResponse {
                context,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::RefreshAuthMethods(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.agent_auth_contexts.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_agent_account_auth_unavailable",
                    "Agent account authentication is not available on this service",
                )
            })?;
            let result = source.refresh_auth_methods(request.agent_id.clone()).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                request.agent_id.as_str(),
                "Agent auth methods refreshed",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(vibex_core::RemoteAgentRefreshAuthMethodsResponse {
                catalog: result?,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::AuthenticateAgent(request) => {
            let agent_id = request.agent_id.clone();
            let auth = authorize_agent_action(
                &manager,
                request.auth.clone(),
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager.authenticate_agent(request.into_request()).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                agent_id.as_str(),
                "Agent sign-in started",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteAgentAuthenticateResponse {
                method_id: result.method_id,
                terminal: result.terminal,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::CancelAuthentication(request) => {
            let agent_id = request.agent_id.clone();
            let auth = authorize_agent_action(
                &manager,
                request.auth.clone(),
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager
                .cancel_agent_authentication(request.into_request())
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                agent_id.as_str(),
                "Agent sign-in cancelled",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(vibex_core::RemoteAgentCancelAuthenticationResponse {
                cancelled: result?,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::LogoutAgent(request) => {
            let agent_id = request.agent_id.clone();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager
                .logout_agent(vibex_core::AgentLogoutRequest {
                    agent_id: request.agent_id,
                    provider_profile_id: request.provider_profile_id,
                })
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                agent_id.as_str(),
                "Agent credentials released",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(vibex_core::RemoteAgentLogoutResponse { logged_out: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::DiscoverCommands(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.composer_commands.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_composer_commands_unavailable",
                    "composer command discovery is not available on this service",
                )
            })?;
            let discovery = source.discover_commands(request.request).await?;
            serde_json::to_value(vibex_core::RemoteAgentDiscoverCommandsResponse { discovery })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ExecuteCommand(request) => {
            let session_id = request.request.session_id.clone();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = manager
                .execute_command_until_dispatched(request.request)
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                session_id.as_str(),
                "Agent command execution",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(RemoteAgentExecuteCommandResponse { result })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_agent_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_agent_request_part_3(
    state: &RemoteRouterState,
    manager: Arc<AgentManager>,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteAgentRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteAgentRequest::UpdateAuthEnvironment(request) => {
            let agent_id = request.agent_id.clone();
            let auth = authorize_agent_action(
                &manager,
                request.auth.clone(),
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.agent_auth_contexts.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_agent_account_auth_unavailable",
                    "Agent account authentication is not available on this service",
                )
            })?;
            let result = source
                .update_agent_auth_environment(request.into_request())
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                agent_id.as_str(),
                "Agent authentication credentials stored",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            serde_json::to_value(vibex_core::RemoteAgentUpdateAuthEnvironmentResponse {
                profile: result?,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ListAuthMethods(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let catalog = remote_agent_auth_contexts(state)?
                .list_auth_methods(request.agent_id)
                .await?;
            serde_json::to_value(vibex_core::RemoteAgentAuthMethodListResponse { catalog })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::AuthenticateContext(request) => {
            let target_id = request.request.auth_context_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_agent_auth_contexts(state)?
                .authenticate_context(request.request)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(error, "Agent account authentication failed")
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent account authentication",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteAgentAuthenticateContextResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetAuthenticationOperation(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id),
                correlation_id,
            )?;
            let operation = remote_agent_auth_contexts(state)?
                .get_authentication_operation(request.operation_id)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(
                        error,
                        "Agent authentication operation could not be read",
                    )
                })?;
            serde_json::to_value(vibex_core::RemoteAgentAuthenticationOperationResponse {
                operation,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ForwardAuthCallback(request) => {
            let target_id = request.request.operation_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_agent_auth_contexts(state)?
                .forward_auth_callback(request.request)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(
                        error,
                        "Agent authentication callback could not be forwarded",
                    )
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent authentication OAuth callback forward",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let response = result?;
            serde_json::to_value(vibex_core::RemoteAgentForwardAuthCallbackResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::CancelContextAuthentication(request) => {
            let target_id = request.request.auth_context_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_agent_auth_contexts(state)?
                .cancel_authentication(request.request)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(
                        error,
                        "Agent account authentication could not be cancelled",
                    )
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent account authentication cancellation",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteAgentAuthContextMutationResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::VerifyAuthContext(request) => {
            let target_id = request.request.auth_context_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_agent_auth_contexts(state)?
                .verify_context(request.request)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(error, "Agent account verification failed")
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent account verification",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteAgentAuthContextMutationResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::RefreshAuthModels(request) => {
            let target_id = request.request.auth_context_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_agent_auth_contexts(state)?
                .refresh_models(request.request)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(error, "Agent account model refresh failed")
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent account model refresh",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteAgentAuthContextMutationResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::PreviewAuthLogout(request) => {
            let target_id = request.auth_context_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let preview = remote_agent_auth_contexts(state)?
                .logout_preview(request.auth_context_id)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(
                        error,
                        "Agent account logout impact could not be inspected",
                    )
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent account logout impact preview",
                preview.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let preview = preview?;
            serde_json::to_value(vibex_core::RemoteAgentAuthLogoutPreviewResponse { preview })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::LogoutAuthContext(request) => {
            let target_id = request.request.auth_context_id.as_str().to_string();
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentAuthentication,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = remote_agent_auth_contexts(state)?
                .logout(request.request)
                .await
                .map_err(|error| {
                    safe_remote_agent_auth_error(error, "Agent account logout failed")
                });
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentAuthentication,
                target_id,
                "Agent account logout",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(vibex_core::RemoteAgentAuthContextMutationResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetRuntimeSelection(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let runtime_selection = remote_runtime_selection(state)?;
            let state = runtime_selection.get_selection_state(&request.session_id)?;
            serde_json::to_value(RemoteAgentRuntimeSelectionResponse { state })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SetDesiredRuntime(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let state = remote_runtime_selection(state)?
                .set_desired_runtime(request.request)
                .await?;
            serde_json::to_value(RemoteAgentSetDesiredRuntimeResponse { state })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::CancelRuntimeSwitch(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let state = remote_runtime_selection(state)?
                .cancel_switch(request.request)
                .await?;
            serde_json::to_value(RemoteAgentCancelRuntimeSwitchResponse { state })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetRuntimeSnapshot(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            manager.get_session(&request.session_id).await?;
            let lifecycle = remote_runtime_lifecycle(state)?;
            let snapshot = lifecycle.snapshot(&request.session_id)?;
            serde_json::to_value(RemoteAgentRuntimeSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetSessionTokenUsage(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            manager.get_session(&request.session_id).await?;
            let source = remote_agent_usage(state)?;
            let usage = source.session_token_usage(&request.session_id).await?;
            serde_json::to_value(RemoteAgentSessionTokenUsageResponse { usage })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetSessionTurnTokenUsage(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            manager.get_session(&request.session_id).await?;
            let source = remote_agent_usage(state)?;
            let turns = source.session_turn_token_usage(&request.session_id).await?;
            serde_json::to_value(RemoteAgentSessionTurnTokenUsageResponse { turns })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::UsageStatistics(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_agent_usage(state)?;
            let statistics = source.usage_statistics(request.request).await?;
            serde_json::to_value(RemoteAgentUsageStatisticsResponse { statistics })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetSubscriptionQuota(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_agent_usage(state)?;
            let quota = source
                .agent_subscription_quota(&request.agent_id, request.force_refresh)
                .await?;
            serde_json::to_value(RemoteAgentSubscriptionQuotaResponse { quota })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ListSubscriptionQuotas(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_agent_usage(state)?;
            let list = source
                .list_agent_subscription_quotas(request.force_refresh)
                .await?;
            serde_json::to_value(RemoteAgentSubscriptionQuotaListResponse { list })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetRuntimeProcessSnapshot(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let lifecycle = remote_runtime_lifecycle(state)?;
            let snapshot = lifecycle.process_snapshot(&request.process_id)?;
            serde_json::to_value(RemoteAgentRuntimeProcessSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetRuntimeEvents(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            manager.get_session(&request.request.session_id).await?;
            let lifecycle = remote_runtime_lifecycle(state)?;
            let batch = lifecycle.events(
                &request.request.session_id,
                request.request.after.as_ref(),
                request.request.limit.map(|limit| limit as usize),
            )?;
            serde_json::to_value(RemoteAgentRuntimeEventsResponse { batch })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::AttachRuntime(request) => {
            if !matches!(
                request.request.role,
                RuntimeLeaseRole::Owner | RuntimeLeaseRole::Viewer
            ) {
                return Err(VibexError::validation(
                    "runtime_lease_internal_role_forbidden",
                    "internal runtime lease roles cannot be requested by clients",
                ));
            }
            let action = if request.request.role == RuntimeLeaseRole::Owner {
                RemoteActionClass::MutateAgentSession
            } else {
                RemoteActionClass::ReadAgentSession
            };
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                action,
                Some(request_id),
                correlation_id,
            )?;
            manager.get_session(&request.request.session_id).await?;
            let lifecycle = remote_runtime_lifecycle(state)?;
            let scope = format!("remote:{}", auth.device_id.as_str());
            let response = lifecycle.attach(request.request, scope).await?;
            serde_json::to_value(RemoteAgentAttachRuntimeResponse { response })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_agent_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_agent_request_part_4(
    state: &RemoteRouterState,
    manager: Arc<AgentManager>,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteAgentRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteAgentRequest::DetachRuntime(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            manager.get_session(&request.request.session_id).await?;
            let lifecycle = remote_runtime_lifecycle(state)?;
            let scope = format!("remote:{}", auth.device_id.as_str());
            let response = lifecycle.detach(request.request, scope).await?;
            serde_json::to_value(RemoteAgentDetachRuntimeResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetSidebarOrganization(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = remote_sidebar_organization(state)?
                .sidebar_organization()
                .await?;
            serde_json::to_value(RemoteSidebarOrganizationResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::MutateSidebarOrganization(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let snapshot = remote_sidebar_organization(state)?
                .mutate_sidebar_organization(request.mutation, request.expected_revision)
                .await?;
            serde_json::to_value(RemoteSidebarOrganizationResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::GetMessageSubmission(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let coordinator = state.message_submission.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_agent_message_submission_unavailable",
                    "remote Agent message submission state is not available on this service",
                )
            })?;
            let submission = coordinator.get_submission(&request.request)?;
            serde_json::to_value(RemoteAgentMessageSubmissionResponse { submission })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ReplaceUserMessage(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let coordinator = state.message_submission.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_agent_message_submission_unavailable",
                    "remote Agent message submission state is not available on this service",
                )
            })?;
            let session_id = request.payload.message.session_id.clone();
            let granted_by = format!("human:device:{}", auth.device_id);
            // The team service builds the same mention context as a local
            // edit (route note plus referenced-session digests).
            let handled = match state.team_service.as_ref() {
                Some(team) => {
                    team.replace_user_message_with_mentions(
                        request.payload.clone(),
                        granted_by.clone(),
                    )
                    .await
                }
                None => None,
            };
            let result = match handled {
                Some(result) => result,
                None => {
                    coordinator
                        .replace_user_message_with_mentions_until_dispatched(
                            vibex_agent::ReplaceUserMessageRequest {
                                user_sequence: request.payload.user_sequence,
                                expected_end_sequence: request.payload.expected_end_sequence,
                                message: request.payload.message,
                            },
                            &granted_by,
                        )
                        .await
                }
            };
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                session_id.as_str(),
                "Agent user message replace",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let items = result?;
            serde_json::to_value(RemoteAgentReplaceUserMessageResponse { items })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SendMessage(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let session_id = request.request.session_id.clone();
            let result = manager.send_message_until_dispatched(request.request).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                session_id.as_str(),
                "Agent message submission",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let appended_items = result?;
            serde_json::to_value(RemoteAgentSendMessageResponse { appended_items })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::NativeSteeringSupported(request) => {
            let _auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let supported = manager
                .native_steering_supported(&request.session_id)
                .await?;
            serde_json::to_value(RemoteAgentNativeSteeringSupportedResponse { supported })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SteerMessage(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            // Security: never trust client-supplied authority prompt_context or
            // provenance over the remote wire. Clamp to server-authorized
            // HumanInput and strip prompt_context.
            let mut sanitized = request.request;
            sanitized.prompt_context = None;
            sanitized.provenance = vibex_core::MessageProvenance::HumanInput;
            let session_id = sanitized.session_id.clone();
            let is_bot_session = if let Some(bot_service) = state.bot_service.as_ref() {
                bot_service.is_bot_session(&session_id)?
            } else {
                let conn = manager.database_pool().open_migrated()?;
                vibex_db::BotSessionRepository::is_bot_session(&conn, &session_id)?
            };
            let result = if is_bot_session {
                if auth.device_role == RemoteDeviceRole::PeerInstance {
                    Err(VibexError::new(
                        ErrorCategory::Permission,
                        "remote_permission_denied",
                        "peer instances may not steer Bot sessions directly",
                    ))
                } else if let Some(bot_service) = state.bot_service.as_ref() {
                    let actor_label = format!("human:device:{}", auth.device_id);
                    bot_service.steer_bot_message(sanitized, actor_label).await
                } else {
                    Err(VibexError::capability(
                        "bot_service_unavailable",
                        "Bot capabilities are unavailable on this runtime",
                    ))
                }
            } else {
                manager.steer_message(sanitized).await
            };
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                session_id.as_str(),
                "Agent message steering",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            serde_json::to_value(RemoteAgentSteerMessageResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ContinueTurn(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let session_id = request.request.session_id.clone();
            let result = manager
                .continue_turn_until_dispatched(request.request)
                .await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                session_id.as_str(),
                "Agent turn continuation",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let appended_items = result?;
            serde_json::to_value(RemoteAgentContinueTurnResponse { appended_items })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::Interrupt(request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::MutateAgentSession,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let session_id = request.session_id.clone();
            let result = manager.interrupt(&request.session_id).await;
            audit_agent_mutation(
                &manager,
                Some(auth.device_id),
                RemoteAuditTargetKind::AgentSession,
                session_id.as_str(),
                "Agent turn interrupt",
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(RemoteAgentInterruptResponse { interrupted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ResolvePermission(mut request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ResolvePermission,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            validate_permission_resolution(&request.request)?;
            request.request.resolution.responder_device_id = Some(auth.device_id);
            let device_id = request.request.resolution.responder_device_id.clone();
            let permission_request_id = request.request.request_id.clone();
            let resolution_note = request.request.resolution.note.clone();
            let item_result = manager.resolve_permission(request.request).await;
            audit_agent_mutation(
                &manager,
                device_id,
                RemoteAuditTargetKind::Permission,
                permission_request_id.as_str(),
                "Permission resolution",
                item_result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let item = item_result?;
            if let Ok(Some(run_id)) = vibex_agent::AutomationGraphRunner::new(&manager)
                .find_waiting_run_for_permission(&permission_request_id)
                && let Ok(vibex_agent::ResumePreparation::Ready {
                    graph,
                    run,
                    initial_loopbacks,
                }) = vibex_agent::AutomationGraphRunner::new(&manager).prepare_resume_run(
                    vibex_core::AutomationRunResumeRequest {
                        run_id,
                        note: resolution_note,
                        now_ms: None,
                    },
                )
            {
                let bg_manager = Arc::clone(&manager);
                let now_ms = unix_timestamp_ms();
                tokio::spawn(async move {
                    let _ = vibex_agent::AutomationGraphRunner::new(&bg_manager)
                        .execute_run_with_initial_loopbacks(*graph, run, now_ms, initial_loopbacks)
                        .await;
                });
            }
            serde_json::to_value(RemoteAgentResolvePermissionResponse { item })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ResolveElicitation(mut request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ResolveElicitation,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            validate_elicitation_resolution(&request.request)?;
            request.request.resolution.responder_device_id = Some(auth.device_id);
            let device_id = request.request.resolution.responder_device_id.clone();
            let elicitation_request_id = request.request.request_id.clone();
            let item_result = manager.resolve_elicitation(request.request).await;
            audit_agent_mutation(
                &manager,
                device_id,
                RemoteAuditTargetKind::Elicitation,
                elicitation_request_id.as_str(),
                "Elicitation resolution",
                item_result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let item = item_result?;
            serde_json::to_value(RemoteAgentResolveElicitationResponse { item })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SubmitUiSurface(mut request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ResolveElicitation,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            request.request.actor_device_id = Some(auth.device_id);
            let device_id = request.request.actor_device_id.clone();
            let surface_id = request.request.surface_id.clone();
            let item_result = manager.submit_ui_surface(request.request).await;
            audit_agent_mutation(
                &manager,
                device_id,
                RemoteAuditTargetKind::Elicitation,
                surface_id.as_str(),
                "UI surface submission",
                item_result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let item = item_result?;
            serde_json::to_value(RemoteAgentSubmitUiSurfaceResponse { item })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::DismissUiSurface(mut request) => {
            let auth = authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ResolveElicitation,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            request.request.actor_device_id = Some(auth.device_id);
            let device_id = request.request.actor_device_id.clone();
            let surface_id = request.request.surface_id.clone();
            let item_result = manager.dismiss_ui_surface(request.request).await;
            audit_agent_mutation(
                &manager,
                device_id,
                RemoteAuditTargetKind::Elicitation,
                surface_id.as_str(),
                "UI surface dismissal",
                item_result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let item = item_result?;
            serde_json::to_value(RemoteAgentDismissUiSurfaceResponse { item })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ReadUiSurfaceHtml(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let response = manager.read_ui_surface_html(request.request)?;
            serde_json::to_value(RemoteAgentReadUiSurfaceHtmlResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ReadUiSurfaceSnapshot(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let response = manager.read_ui_surface_snapshot(request.request)?;
            serde_json::to_value(RemoteAgentReadUiSurfaceSnapshotResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::SetUiSurfacePinned(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ResolveElicitation,
                Some(request_id),
                correlation_id,
            )?;
            let item = manager.set_ui_surface_pinned(request.request)?;
            serde_json::to_value(RemoteAgentSetUiSurfacePinnedResponse { item })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::ProxyMcpAppBridge(request) => {
            authorize_agent_action(
                &manager,
                request.auth,
                RemoteActionClass::ResolveElicitation,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.mcp_app_bridge.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "mcp_app_bridge_unavailable",
                    "MCP App bridge service is not enabled on this authority",
                )
            })?;
            let response = source.proxy_mcp_app_bridge(request.request).await?;
            serde_json::to_value(RemoteAgentProxyMcpAppBridgeResponse { response })
                .map_err(remote_payload_encode_error)
        }
        RemoteAgentRequest::CatchUp(request) => {
            authorize_agent_action(
                &manager,
                request.auth.clone(),
                RemoteActionClass::ReadAgentSession,
                Some(request_id),
                correlation_id,
            )?;
            let response = catch_up_agent_timeline(&manager, request).await?;
            serde_json::to_value(response).map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_agent_request routed an unexpected variant"),
    }
}

/// Where the authority keeps the workspace it hands to a session that has no
/// project of its own.
///
/// The root is authoritative state, not scratch space: a session keeps
/// referencing it by workspace id long after creation, and the runtime
/// materializes the Agent inside it. It therefore lives beside the
/// authoritative database — the runtime home, which is also the only volume
/// the documented container deployment persists — instead of in the operating
/// system's temporary directory, which a container recreation or a host reboot
/// empties while the workspace row survives in that database.
fn temporary_session_root_for_database(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join("tmp")
        .join("vibex")
        .join("sessions")
}

/// Creates and resolves the authority's temporary session root.
///
/// A remote client without a published workspace asks for this instead of
/// proposing a path that only exists on the machine in front of the user.
fn ensure_temporary_session_root(root: &Path) -> VibexResult<String> {
    vibex_core::workspace::ensure_temporary_session_root(root)
}

/// Lists one directory a paired client may browse on the authority host.
///
/// Browsing is bounded by the runtime's configured browse roots: the client
/// supplies a path, the authority resolves it and refuses anything that
/// canonicalizes outside those roots, so a paired device cannot walk the
/// authority's filesystem. The client never has to know a path in advance,
/// which is what makes the picker usable against a container whose mount
/// namespace differs from the machine that drives it.
fn browse_authority_directories(
    runtime: &RemoteWorkbenchRuntime,
    requested: Option<&str>,
    whole_filesystem: bool,
) -> VibexResult<vibex_core::RemoteWorkspaceDirectoryListing> {
    let roots = resolved_browse_roots(runtime.browse_roots())?;
    let target = match requested.map(str::trim).filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => roots[0].clone(),
    };
    let canonical = target.canonicalize().map_err(|error| {
        VibexError::validation(
            "remote_directory_unavailable",
            "the requested directory does not exist on the authority host",
        )
        .with_recovery_hint("Choose one of the listed browse roots, or a directory inside one")
        .with_diagnostic("error", error.to_string())
    })?;
    if !canonical.is_dir() {
        return Err(VibexError::validation(
            "remote_directory_not_directory",
            "the requested path is not a directory on the authority host",
        )
        .with_recovery_hint("Choose one of the listed browse roots, or a directory inside one"));
    }
    // A device with full control browses the host as the host itself does: the
    // filesystem's own root is its boundary, and "up" stops there. Everything
    // else stays inside the configured roots.
    let root = if whole_filesystem {
        canonical
            .ancestors()
            .last()
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf()
    } else {
        roots
            .iter()
            .find(|root| canonical.starts_with(root))
            .ok_or_else(|| {
                VibexError::validation(
                    "remote_directory_outside_roots",
                    "the requested directory is outside the authority's browse roots",
                )
                .with_recovery_hint("Browse one of the roots the runtime exposes")
            })?
            .clone()
    };
    let entries = list_browse_directories(&canonical)?;
    let parent = (canonical != root)
        .then(|| canonical.parent().map(Path::to_path_buf))
        .flatten()
        .filter(|parent| parent.starts_with(&root))
        .map(|parent| parent.to_string_lossy().into_owned());
    Ok(vibex_core::RemoteWorkspaceDirectoryListing {
        // The picker offers these as quick locations. A full-control device
        // starts from the filesystem root and still keeps the configured
        // roots as its shortcuts.
        roots: roots
            .iter()
            .map(|root| root.to_string_lossy().into_owned())
            .collect(),
        path: canonical.to_string_lossy().into_owned(),
        parent,
        entries,
    })
}

/// Canonical browse roots, in configuration order. A root that cannot be
/// resolved yet (a volume that is not mounted) simply matches nothing until it
/// appears, so an unavailable mount cannot widen the boundary.
fn resolved_browse_roots(roots: &[PathBuf]) -> VibexResult<Vec<PathBuf>> {
    let resolved: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.canonicalize().unwrap_or_else(|_| root.clone()))
        .collect();
    if resolved.is_empty() {
        return Err(VibexError::capability(
            "remote_directory_browse_unavailable",
            "this runtime has no directory browse roots configured",
        ));
    }
    Ok(resolved)
}

const MAX_BROWSE_DIRECTORY_SCAN_ENTRIES: usize = 16_384;
const MAX_BROWSE_DIRECTORY_RETURN_ENTRIES: usize = 2_048;

/// Subdirectories of `root`, hidden entries excluded and sorted
/// case-insensitively, so an authority-side browse reads exactly like the
/// desktop's local picker.
///
/// Entry paths stay lexically inside `root`: a symlinked directory keeps its
/// in-root path, and following it later re-runs the same root check instead of
/// smuggling an out-of-root path into the listing.
fn list_browse_directories(
    root: &Path,
) -> VibexResult<Vec<vibex_core::RemoteWorkspaceDirectoryEntry>> {
    list_browse_directories_with_limits(
        root,
        MAX_BROWSE_DIRECTORY_SCAN_ENTRIES,
        MAX_BROWSE_DIRECTORY_RETURN_ENTRIES,
    )
}

fn list_browse_directories_with_limits(
    root: &Path,
    max_scan_entries: usize,
    max_return_entries: usize,
) -> VibexResult<Vec<vibex_core::RemoteWorkspaceDirectoryEntry>> {
    let read_dir = std::fs::read_dir(root).map_err(|error| {
        VibexError::storage(
            "remote_directory_list_failed",
            "the requested directory could not be listed",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let mut entries = Vec::new();
    for entry in read_dir.take(max_scan_entries).flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // A symlinked directory is browsable; a broken link fails `metadata`
        // and is skipped rather than failing the listing.
        let is_dir = if file_type.is_symlink() {
            entry
                .path()
                .metadata()
                .map(|metadata| metadata.is_dir())
                .unwrap_or(false)
        } else {
            file_type.is_dir()
        };
        if !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        entries.push(vibex_core::RemoteWorkspaceDirectoryEntry {
            name,
            path: entry.path().to_string_lossy().into_owned(),
        });
    }
    entries.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    entries.truncate(max_return_entries);
    Ok(entries)
}

/// How the workspace a remote client asked for relates to the workspaces the
/// authority published.
enum RequestedWorkspace {
    /// The authority published exactly this root and mode.
    Published(vibex_core::WorkspaceRecord),
    /// The authority published this root, but not with the requested mode, so
    /// the session would run against a workspace identity nobody asked for.
    ModeMismatch(vibex_core::WorkspaceRecord),
    /// The authority published exactly this root and mode, but the directory it
    /// points at is gone from the authority host.
    RootMissing(vibex_core::WorkspaceRecord),
}

fn published_agent_session_request(
    manager: &AgentManager,
    mut request: vibex_core::CreateAgentSessionRequest,
) -> VibexResult<vibex_core::CreateAgentSessionRequest> {
    let workspace =
        resolve_published_workspace(manager, &request.workspace_root, request.workspace_mode)?;
    request.workspace_root = workspace.root_path;
    Ok(request)
}

fn published_terminal_session_request(
    manager: &AgentManager,
    mut request: vibex_core::CreateTerminalSessionRequest,
) -> VibexResult<vibex_core::CreateTerminalSessionRequest> {
    let workspace =
        resolve_published_workspace(manager, &request.workspace_root, request.workspace_mode)?;
    request.workspace_root = workspace.root_path;
    Ok(request)
}

fn resolve_published_workspace(
    manager: &AgentManager,
    workspace_root: &str,
    workspace_mode: vibex_core::WorkspaceMode,
) -> VibexResult<vibex_core::WorkspaceRecord> {
    match classify_requested_workspace(manager, workspace_root, workspace_mode)? {
        RequestedWorkspace::Published(workspace) => Ok(workspace),
        RequestedWorkspace::ModeMismatch(workspace) => Err(VibexError::validation(
            "remote_agent_workspace_mode_mismatch",
            "the workspace is published with a different mode than this session requested; select the workspace again",
        )
        .with_recovery_hint(
            "A session uses the mode of the workspace it targets; a new worktree has to be created first",
        )
        .with_diagnostic("workspaceId", workspace.id.as_str())),
        RequestedWorkspace::RootMissing(workspace) => Err(VibexError::validation(
            "remote_agent_workspace_root_missing",
            "the workspace is published by the authority host, but its directory no longer exists there; open the workspace again or choose another project",
        )
        .with_recovery_hint(
            "A workspace root on an ephemeral path does not survive a restart of the authority host",
        )
        .with_diagnostic("workspaceId", workspace.id.as_str())),
    }
}

/// Resolves the `(root, mode)` pair a remote client asked for against the
/// workspaces the authority published.
///
/// A session may only target a workspace the authority itself published: the
/// requested root has to resolve on the authority host, and an active row has
/// to carry both that canonical root and the requested mode. The
/// client-supplied root is never used as a path, so a paired device cannot
/// point a session at a directory of its choosing.
///
/// Naming the two recoverable cases adds no filesystem oracle: each root they
/// mention is already published, and therefore already listed for every device
/// that may reach this point by `ListWorkspaces`.
fn classify_requested_workspace(
    manager: &AgentManager,
    workspace_root: &str,
    workspace_mode: vibex_core::WorkspaceMode,
) -> VibexResult<RequestedWorkspace> {
    let conn = manager.database_pool().open_migrated()?;
    let workspaces = WorkspaceRepository::list(&conn)?;
    let requested_root = Path::new(workspace_root);
    let requested_canonical = requested_root.canonicalize().ok();
    if let Some(requested_canonical) = requested_canonical.as_deref()
        && let Some((_, workspace)) = workspaces.iter().find(|(_, workspace)| {
            workspace.mode == workspace_mode
                && Path::new(&workspace.root_path)
                    .canonicalize()
                    .is_ok_and(|root| root == requested_canonical)
        })
    {
        return Ok(RequestedWorkspace::Published(workspace.clone()));
    }
    // Reaching this point means no published pair matched. A row that carries
    // the requested root still tells the client which of its two inputs was
    // wrong: the mode it asked for, or the directory the authority recorded.
    let mut missing = None;
    let mut mismatched = None;
    for (_, workspace) in &workspaces {
        if Path::new(&workspace.root_path) != requested_root {
            continue;
        }
        let root_resolves = Path::new(&workspace.root_path).canonicalize().is_ok();
        if workspace.mode == workspace_mode && !root_resolves {
            missing = Some(workspace.clone());
            break;
        }
        if workspace.mode != workspace_mode && root_resolves && mismatched.is_none() {
            mismatched = Some(workspace.clone());
        }
    }
    if let Some(workspace) = missing {
        return Ok(RequestedWorkspace::RootMissing(workspace));
    }
    if let Some(workspace) = mismatched {
        return Ok(RequestedWorkspace::ModeMismatch(workspace));
    }
    Err(VibexError::validation(
        "remote_agent_workspace_not_published",
        "the requested workspace is not published by the authority",
    ))
}

fn remote_runtime_selection(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<RuntimeSelectionService>> {
    state.runtime_selection.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_runtime_selection_unavailable",
            "remote Agent runtime selection is not available on this service",
        )
    })
}

fn remote_runtime_catalog(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteRuntimeOptionCatalogSource>> {
    state.runtime_catalog.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_runtime_catalog_unavailable",
            "remote Agent runtime option catalog is not available on this service",
        )
    })
}

fn remote_timeline_display_settings(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteAgentTimelineDisplaySettingsSource>> {
    state.timeline_display_settings.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_timeline_display_settings_unavailable",
            "desktop timeline display settings are not available on this service",
        )
    })
}

fn remote_composer_drafts(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteAgentComposerDraftSource>> {
    state.composer_drafts.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_composer_draft_unavailable",
            "desktop composer drafts are not available on this service",
        )
    })
}

fn remote_sidebar_organization(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteSidebarOrganizationSource>> {
    state.sidebar_organization.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_sidebar_organization_unavailable",
            "the desktop shell is not attached, so its sidebar layout cannot be read",
        )
    })
}

fn remote_agent_auth_contexts(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteAgentAuthContextSource>> {
    state.agent_auth_contexts.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_account_auth_unavailable",
            "remote Agent account authentication is not available on this service",
        )
    })
}

fn remote_agent_usage(state: &RemoteRouterState) -> VibexResult<&Arc<dyn RemoteAgentUsageSource>> {
    state.agent_usage.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_usage_unavailable",
            "Agent usage is not available on this service",
        )
    })
}

fn remote_runtime_lifecycle(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<RuntimeLifecycleService>> {
    state.runtime_lifecycle.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_runtime_lifecycle_unavailable",
            "remote Agent runtime lifecycle is not available on this service",
        )
    })
}

/// A workspace or project deletion soft-deletes its sessions in the same
/// transaction, behind the Agent manager. The catalogue records them as
/// removed (with the workspace change), and the manager announces them so the
/// host's own session list and every other removal listener drop them too.
fn record_owned_sessions_removed(state: &RemoteRouterState, removed: Vec<VibexSessionId>) {
    state.catalog.record(
        removed
            .iter()
            .cloned()
            .map(CatalogChangeKind::SessionRemoved)
            .chain([CatalogChangeKind::Workspaces]),
    );
    if let Some(manager) = state.agent_manager.as_ref() {
        manager.announce_sessions_removed(removed);
    }
}

async fn dispatch_workbench_request(
    state: &RemoteRouterState,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteWorkbenchRequest,
) -> VibexResult<serde_json::Value> {
    let runtime = state.workbench.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_workbench_unavailable",
            "remote workbench APIs are not available on this service",
        )
    })?;

    match request {
        request @ (RemoteWorkbenchRequest::ListWorkspaces(..)
        | RemoteWorkbenchRequest::OpenWorkspace(..)
        | RemoteWorkbenchRequest::EnsureTemporarySessionRoot(..)
        | RemoteWorkbenchRequest::BrowseDirectories(..)
        | RemoteWorkbenchRequest::DeleteWorkspace(..)
        | RemoteWorkbenchRequest::DeleteProject(..)
        | RemoteWorkbenchRequest::RenameProject(..)
        | RemoteWorkbenchRequest::FileListTree(..)
        | RemoteWorkbenchRequest::FileRead(..)
        | RemoteWorkbenchRequest::FileReadHexSlice(..)
        | RemoteWorkbenchRequest::FileReadLinesWindow(..)
        | RemoteWorkbenchRequest::FileSearch(..)
        | RemoteWorkbenchRequest::FileWrite(..)
        | RemoteWorkbenchRequest::FileWriteBytes(..)
        | RemoteWorkbenchRequest::FileDelete(..)
        | RemoteWorkbenchRequest::FileRename(..)
        | RemoteWorkbenchRequest::FileCreateDirectory(..)
        | RemoteWorkbenchRequest::FileCopy(..)
        | RemoteWorkbenchRequest::FileTrash(..)
        | RemoteWorkbenchRequest::FileFormat(..)
        | RemoteWorkbenchRequest::GitStatus(..)
        | RemoteWorkbenchRequest::GitDiff(..)
        | RemoteWorkbenchRequest::GitStage(..)
        | RemoteWorkbenchRequest::GitUnstage(..)
        | RemoteWorkbenchRequest::GitRevert(..)
        | RemoteWorkbenchRequest::GitApplyPatch(..)) => {
            Box::pin(dispatch_workbench_request_part_1(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteWorkbenchRequest::GitCommit(..)
        | RemoteWorkbenchRequest::GitHistory(..)
        | RemoteWorkbenchRequest::GitCommitDetail(..)
        | RemoteWorkbenchRequest::GitBlame(..)
        | RemoteWorkbenchRequest::GitBranchList(..)
        | RemoteWorkbenchRequest::GitBranchCreate(..)
        | RemoteWorkbenchRequest::GitBranchCheckout(..)
        | RemoteWorkbenchRequest::GitBranchDelete(..)
        | RemoteWorkbenchRequest::GitBranchRename(..)
        | RemoteWorkbenchRequest::GitMerge(..)
        | RemoteWorkbenchRequest::GitRebase(..)
        | RemoteWorkbenchRequest::GitStash(..)
        | RemoteWorkbenchRequest::GitStashDetail(..)
        | RemoteWorkbenchRequest::GitRemoteAction(..)
        | RemoteWorkbenchRequest::GitWorktreeEligibility(..)
        | RemoteWorkbenchRequest::GitWorktreeCreate(..)
        | RemoteWorkbenchRequest::GitWorktreeSetReadiness(..)
        | RemoteWorkbenchRequest::GitWorktreeMergePlan(..)
        | RemoteWorkbenchRequest::GitWorktreeMerge(..)
        | RemoteWorkbenchRequest::GitWorktreeResolveConflict(..)
        | RemoteWorkbenchRequest::GitWorktreeStageConflicts(..)
        | RemoteWorkbenchRequest::GitWorktreeBindAssistanceSession(..)) => {
            Box::pin(dispatch_workbench_request_part_2(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
        request @ (RemoteWorkbenchRequest::GitWorktreeContinueMerge(..)
        | RemoteWorkbenchRequest::GitWorktreeAbortMerge(..)
        | RemoteWorkbenchRequest::GitWorktreeArchivePreflight(..)
        | RemoteWorkbenchRequest::GitWorktreeArchive(..)
        | RemoteWorkbenchRequest::GitWorktreeRestorePreflight(..)
        | RemoteWorkbenchRequest::GitWorktreeRestore(..)
        | RemoteWorkbenchRequest::GitWorktreeDiscardPreflight(..)
        | RemoteWorkbenchRequest::GitWorktreeDiscard(..)
        | RemoteWorkbenchRequest::GitWorktreeRenameBranch(..)
        | RemoteWorkbenchRequest::GitWorktreeSnapshot(..)
        | RemoteWorkbenchRequest::TerminalList(..)
        | RemoteWorkbenchRequest::TerminalCreate(..)
        | RemoteWorkbenchRequest::TerminalSnapshot(..)
        | RemoteWorkbenchRequest::TerminalWrite(..)
        | RemoteWorkbenchRequest::TerminalResize(..)
        | RemoteWorkbenchRequest::TerminalSwitchShell(..)
        | RemoteWorkbenchRequest::ProjectPortExportStart(..)
        | RemoteWorkbenchRequest::ProjectPortExportStatus(..)
        | RemoteWorkbenchRequest::ProjectPortDownloadChunk(..)
        | RemoteWorkbenchRequest::ProjectPortRelease(..)
        | RemoteWorkbenchRequest::TerminalKill(..)
        | RemoteWorkbenchRequest::BrowserRpc(..)
        | RemoteWorkbenchRequest::ComputerRpc(..)
        | RemoteWorkbenchRequest::OfficeRpc(..)
        | RemoteWorkbenchRequest::PdfRpc(..)
        | RemoteWorkbenchRequest::DataRpc(..)
        | RemoteWorkbenchRequest::ArchiveRpc(..)
        | RemoteWorkbenchRequest::MediaRpc(..)) => {
            Box::pin(dispatch_workbench_request_part_3(
                state,
                runtime,
                request_id,
                correlation_id,
                request,
            ))
            .await
        }
    }
}

#[inline(never)]
async fn dispatch_workbench_request_part_1(
    state: &RemoteRouterState,
    runtime: &RemoteWorkbenchRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteWorkbenchRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteWorkbenchRequest::ListWorkspaces(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let conn = runtime.db_pool.open_migrated()?;
            let bot_home_workspace_ids: std::collections::HashSet<vibex_core::WorkspaceId> =
                vibex_db::BotRepository::list(&conn, true)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|bot| bot.home_workspace_id)
                    .collect();
            let sessions = SessionRepository::list(&conn, false)?;
            let mut agent_running_workspaces = std::collections::HashSet::new();
            let mut pending_permission_workspaces = std::collections::HashSet::new();
            for session in &sessions {
                match session.state {
                    AgentSessionState::Running => {
                        agent_running_workspaces.insert(session.workspace_id.clone());
                    }
                    AgentSessionState::NeedsInput => {
                        pending_permission_workspaces.insert(session.workspace_id.clone());
                    }
                    _ => {}
                }
            }
            let dirty_workspaces =
                GitSnapshotRepository::dirty_workspace_ids(&conn).unwrap_or_default();
            let home_dir = runtime.db_path.parent();
            let mut workspaces = Vec::new();
            for (project, workspace) in WorkspaceRepository::list(&conn)? {
                if bot_home_workspace_ids.contains(&workspace.id)
                    || vibex_core::is_bot_home_root_path(&workspace.root_path, home_dir)
                {
                    continue;
                }
                workspaces.push(workspace_summary_for_list(
                    &runtime.terminals,
                    &agent_running_workspaces,
                    &pending_permission_workspaces,
                    &dirty_workspaces,
                    project,
                    workspace,
                )?);
            }
            serde_json::to_value(RemoteWorkbenchListWorkspacesResponse { workspaces })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::OpenWorkspace(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let summary = open_workspace_summary(runtime, request.request)?;
            // Opening a root the authority did not know adds it to the list.
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteWorkbenchOpenWorkspaceResponse { summary })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::EnsureTemporarySessionRoot(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id),
                correlation_id,
            )?;
            let root = ensure_temporary_session_root(runtime.temp_session_root())?;
            // Publish the root before a create can target it: a remote client
            // may only create sessions in workspaces the authority knows.
            let connection = runtime.db_pool.open_migrated()?;
            WorkspaceRepository::ensure(&connection, &root, WorkspaceMode::CurrentCheckout)?;
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteWorkbenchTemporarySessionRootResponse { root })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::BrowseDirectories(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let listing = browse_authority_directories(
                runtime,
                request.path.as_deref(),
                // A device that may drive the terminal can already run any
                // command on this host, so fencing its directory picker to the
                // browse roots buys no safety and only makes the picker
                // useless: the reader can open a shell in `/` but not look at
                // it. Devices that may only read, or only answer prompts, keep
                // the roots — for them the boundary is the whole permission.
                auth.permission_level == RemoteDevicePermissionLevel::FullControl,
            )?;
            serde_json::to_value(RemoteWorkbenchBrowseDirectoriesResponse { listing })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::DeleteWorkspace(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let mut conn = runtime.db_pool.open_migrated()?;
            let result = WorkspaceRepository::delete_workspace(&mut conn, &request.workspace_id);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                request.workspace_id.as_str(),
                format!("Workspace delete: {}", request.workspace_id.as_str()),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let removed = result?;
            record_owned_sessions_removed(state, removed);
            serde_json::to_value(RemoteWorkbenchDeleteWorkspaceResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::DeleteProject(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let mut conn = runtime.db_pool.open_migrated()?;
            let result = WorkspaceRepository::delete_project(&mut conn, &request.project_id);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                request.project_id.as_str(),
                format!("Project delete: {}", request.project_id.as_str()),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let removed = result?;
            record_owned_sessions_removed(state, removed);
            serde_json::to_value(RemoteWorkbenchDeleteProjectResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::RenameProject(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let mut conn = runtime.db_pool.open_migrated()?;
            let result =
                WorkspaceRepository::rename_project(&mut conn, &request.project_id, &request.name);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                request.project_id.as_str(),
                format!("Project rename: {}", request.project_id.as_str()),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let project = result?;
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteWorkbenchRenameProjectResponse { project })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileListTree(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let entries = service.list_tree(&request.request)?;
            serde_json::to_value(RemoteFileTreeResponse { entries })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileRead(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let (conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let mut read = request.request;
            // The largest read a current client asks for; the response says
            // `truncated` past it, as it does past the default.
            read.max_bytes = Some(remote_file_read_bytes(read.max_bytes));
            let file = service.read_file(&read)?;
            RecentFileRepository::touch(&conn, &read.workspace_id, &file.path)?;
            serde_json::to_value(RemoteFileReadResponse { file })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileReadHexSlice(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let slice = service.read_file_hex_slice(&request.request)?;
            serde_json::to_value(RemoteFileReadHexSliceResponse { slice })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileReadLinesWindow(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let window = service.read_file_lines_window(&request.request)?;
            serde_json::to_value(RemoteFileReadLinesWindowResponse { window })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileSearch(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let results = service.search(&request.request)?;
            serde_json::to_value(RemoteFileSearchResponse { results })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileWrite(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let (conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let result = service.write_file(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_write",
                format!("File write: {}", request.request.path),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let file = result?;
            RecentFileRepository::touch(&conn, &request.request.workspace_id, &file.path)?;
            serde_json::to_value(RemoteFileWriteResponse { file })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileWriteBytes(request) => {
            use base64::Engine as _;
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(request.request.bytes_base64.trim())
                .map_err(|error| {
                    VibexError::validation(
                        "file_write_bytes_invalid_base64",
                        "binary file payload is not valid base64",
                    )
                    .with_diagnostic("error", error.to_string())
                })?;
            if decoded.len() > vibex_core::FILE_WRITE_BYTES_MAX_CHUNK_BYTES {
                return Err(VibexError::capability(
                    "file_write_bytes_chunk_too_large",
                    "binary file write chunk exceeds maximum chunk size",
                ));
            }
            let (conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let result = service.write_bytes(
                &request.request.workspace_id,
                &request.request.path,
                &decoded,
                request.request.offset,
                request.request.truncate,
                request.request.create_if_missing,
                request.request.overwrite,
            );
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_write_bytes",
                format!(
                    "Binary file write: {} ({} bytes @ {})",
                    request.request.path,
                    decoded.len(),
                    request.request.offset
                ),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let written = result?;
            if request.request.offset == 0 {
                RecentFileRepository::touch(&conn, &request.request.workspace_id, &written.path)?;
            }
            serde_json::to_value(vibex_core::RemoteFileWriteBytesResponse { result: written })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileDelete(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let result = service.delete_path(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_delete",
                format!("File delete: {}", request.request.path),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(RemoteFileDeleteResponse { deleted: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileRename(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let result = service.rename_path(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_rename",
                format!(
                    "File rename: {} -> {}",
                    request.request.path,
                    request.request.new_path.as_deref().unwrap_or("[missing]")
                ),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let entry = result?;
            serde_json::to_value(RemoteFileRenameResponse { entry })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileCreateDirectory(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let result = service.create_directory(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_create_directory",
                format!("File create directory: {}", request.request.path),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let entry = result?;
            serde_json::to_value(RemoteFileCreateDirectoryResponse { entry })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileCopy(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let result = service.copy_path(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_copy",
                format!(
                    "File copy: {} -> {}",
                    request.request.path,
                    request.request.new_path.as_deref().unwrap_or("[missing]")
                ),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let entry = result?;
            serde_json::to_value(RemoteFileCopyResponse { entry })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileTrash(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateFile,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.workspace_id)?;
            let result = service.trash_paths(&request.workspace_id, &request.paths);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                "file_trash",
                format!("File move to trash ({} paths)", request.paths.len()),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let trashed_count = result?;
            serde_json::to_value(vibex_core::RemoteFileTrashResponse { trashed_count })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::FileFormat(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let (_conn, service) =
                file_service_for_workspace(&runtime.db_pool, &request.request.workspace_id)?;
            let workspace_root = service.root().to_path_buf();
            let req = request.request;
            let formatted = format_remote_workspace_code(
                &workspace_root,
                &req.path,
                req.language.as_deref(),
                &req.content,
            )?;
            let changed = formatted != req.content;
            serde_json::to_value(vibex_core::RemoteFileFormatResponse {
                result: vibex_core::FileFormatResponse { formatted, changed },
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitStatus(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let status = git_status_for_workspace(runtime, &request.workspace_id)?;
            serde_json::to_value(RemoteGitStatusResponse { status })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitDiff(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let diff = vibex_git::diff(root, &request.request)?;
            serde_json::to_value(RemoteGitDiffResponse { diff })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitStage(request) => git_mutation_status(
            runtime,
            request.auth,
            request.request.workspace_id.clone(),
            "git_stage",
            format!("Git stage {} path(s)", request.request.paths.len()),
            request_id,
            correlation_id,
            |root| vibex_git::stage(request.request.workspace_id.clone(), root, &request.request),
        ),
        RemoteWorkbenchRequest::GitUnstage(request) => git_mutation_status(
            runtime,
            request.auth,
            request.request.workspace_id.clone(),
            "git_unstage",
            format!("Git unstage {} path(s)", request.request.paths.len()),
            request_id,
            correlation_id,
            |root| vibex_git::unstage(request.request.workspace_id.clone(), root, &request.request),
        ),
        RemoteWorkbenchRequest::GitRevert(request) => git_mutation_status(
            runtime,
            request.auth,
            request.request.workspace_id.clone(),
            "git_revert",
            format!("Git revert {} path(s)", request.request.paths.len()),
            request_id,
            correlation_id,
            |root| vibex_git::revert(request.request.workspace_id.clone(), root, &request.request),
        ),
        RemoteWorkbenchRequest::GitApplyPatch(request) => git_mutation_status(
            runtime,
            request.auth,
            request.request.workspace_id.clone(),
            "git_apply_patch",
            format!("Git apply patch ({:?})", request.request.mode),
            request_id,
            correlation_id,
            |root| {
                vibex_git::apply_patch(request.request.workspace_id.clone(), root, &request.request)
            },
        ),
        _ => unreachable!("dispatch_workbench_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_workbench_request_part_2(
    state: &RemoteRouterState,
    runtime: &RemoteWorkbenchRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteWorkbenchRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteWorkbenchRequest::GitCommit(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let result = vibex_git::commit(
                request.request.workspace_id.clone(),
                &root,
                &request.request,
            );
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Git,
                "git_commit",
                "Git commit".to_string(),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            let status_after = vibex_git::status(request.request.workspace_id.clone(), root)?;
            persist_git_snapshot_for_status(runtime, &status_after)?;
            serde_json::to_value(RemoteGitCommitResponse {
                result,
                status_after,
            })
            .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitHistory(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let history = vibex_git::history(root, &request.request)?;
            serde_json::to_value(RemoteGitHistoryResponse { history })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitCommitDetail(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let detail = vibex_git::commit_detail(root, &request.request)?;
            serde_json::to_value(RemoteGitCommitDetailResponse { detail })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitBlame(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let blame = vibex_git::blame(root, &request.request)?;
            serde_json::to_value(RemoteGitBlameResponse { blame })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitBranchList(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let root = workspace_root_for_id(runtime, &request.workspace_id)?;
            let branches = vibex_git::branch_list(request.workspace_id, root)?;
            serde_json::to_value(RemoteGitBranchListResponse { branches })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitBranchCreate(request) => {
            let result = git_mutation_status(
                runtime,
                request.auth,
                request.request.workspace_id.clone(),
                "git_branch_create",
                format!("Git branch create: {}", request.request.name),
                request_id,
                correlation_id,
                |root| {
                    vibex_git::branch_create(
                        request.request.workspace_id.clone(),
                        root,
                        &request.request,
                    )
                },
            );
            // `ListWorkspaces` shows each workspace's branch.
            if result.is_ok() {
                state.catalog.record([CatalogChangeKind::Workspaces]);
            }
            result
        }
        RemoteWorkbenchRequest::GitBranchCheckout(request) => {
            let result = git_mutation_status(
                runtime,
                request.auth,
                request.request.workspace_id.clone(),
                "git_branch_checkout",
                format!("Git branch checkout: {}", request.request.name),
                request_id,
                correlation_id,
                |root| {
                    vibex_git::branch_checkout(
                        request.request.workspace_id.clone(),
                        root,
                        &request.request,
                    )
                },
            );
            // `ListWorkspaces` shows each workspace's branch.
            if result.is_ok() {
                state.catalog.record([CatalogChangeKind::Workspaces]);
            }
            result
        }
        RemoteWorkbenchRequest::GitBranchDelete(request) => {
            let result = git_mutation_status(
                runtime,
                request.auth,
                request.request.workspace_id.clone(),
                "git_branch_delete",
                format!("Git branch delete: {}", request.request.name),
                request_id,
                correlation_id,
                |root| {
                    vibex_git::branch_delete(&root, &request.request.name, request.request.force)?;
                    vibex_git::status(request.request.workspace_id.clone(), root)
                },
            );
            if result.is_ok() {
                state.catalog.record([CatalogChangeKind::Workspaces]);
            }
            result
        }
        RemoteWorkbenchRequest::GitBranchRename(request) => {
            let result = git_mutation_status(
                runtime,
                request.auth,
                request.request.workspace_id.clone(),
                "git_branch_rename",
                format!(
                    "Git branch rename: {} -> {}",
                    request.request.old_name, request.request.new_name
                ),
                request_id,
                correlation_id,
                |root| {
                    vibex_git::branch_rename(
                        &root,
                        &request.request.old_name,
                        &request.request.new_name,
                    )?;
                    vibex_git::status(request.request.workspace_id.clone(), root)
                },
            );
            if result.is_ok() {
                state.catalog.record([CatalogChangeKind::Workspaces]);
            }
            result
        }
        RemoteWorkbenchRequest::GitMerge(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let result =
                vibex_git::merge(request.request.workspace_id.clone(), root, &request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Git,
                "git_merge",
                format!("Git merge action: {:?}", request.request.action),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            if let Some(status) = result.status_after.as_ref() {
                persist_git_snapshot_for_status(runtime, status)?;
            }
            serde_json::to_value(RemoteGitMergeResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitRebase(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let result =
                vibex_git::rebase(request.request.workspace_id.clone(), root, &request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Git,
                "git_rebase",
                format!("Git rebase action: {:?}", request.request.action),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            if let Some(status) = result.status_after.as_ref() {
                persist_git_snapshot_for_status(runtime, status)?;
            }
            serde_json::to_value(RemoteGitRebaseResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitStash(request) => {
            let is_read_only = request.request.action == GitStashAction::List;
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                if is_read_only {
                    RemoteActionClass::ReadProject
                } else {
                    RemoteActionClass::MutateGit
                },
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let result =
                vibex_git::stash(request.request.workspace_id.clone(), root, &request.request);
            if !is_read_only {
                audit_workbench_mutation(
                    runtime,
                    &auth,
                    RemoteAuditTargetKind::Git,
                    "git_stash",
                    format!("Git stash action: {:?}", request.request.action),
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            let result = result?;
            if let Some(status) = result.status_after.as_ref() {
                persist_git_snapshot_for_status(runtime, status)?;
            }
            serde_json::to_value(RemoteGitStashResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitStashDetail(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let detail = vibex_git::stash_detail(root, &request.request)?;
            serde_json::to_value(RemoteGitStashDetailResponse { detail })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitRemoteAction(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let result = vibex_git::remote_action(
                request.request.workspace_id.clone(),
                root,
                &request.request,
            );
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Git,
                "git_remote_action",
                format!("Git remote action: {:?}", request.request.kind),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let result = result?;
            if let Some(status) = result.status_after.as_ref() {
                persist_git_snapshot_for_status(runtime, status)?;
            }
            serde_json::to_value(RemoteGitRemoteActionResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeEligibility(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = runtime.worktrees.as_ref().ok_or_else(|| {
                VibexError::validation(
                    "remote_worktree_read_unavailable",
                    "remote worktree snapshots are unavailable",
                )
            })?;
            let eligibility = sanitize_remote_worktree_eligibility(
                source.worktree_eligibility(request.workspace_id).await?,
            );
            serde_json::to_value(RemoteGitWorktreeEligibilityResponse { eligibility })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeCreate(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let result = source
                .create_worktree(
                    request.request,
                    request.expected_revision,
                    request_id,
                    request.idempotency_key,
                )
                .await?;
            // A new worktree is a new workspace in every client's list.
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteGitWorktreeCreateResponse { result })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeSetReadiness(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.set_readiness(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeReadinessResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeMergePlan(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let plan = source.merge_plan(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeMergePlanResponse { plan })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeMerge(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.merge(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeResolveConflict(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.resolve_conflict(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeStageConflicts(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.stage_conflicts(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeBindAssistanceSession(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.bind_assistance_session(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        _ => unreachable!("dispatch_workbench_request routed an unexpected variant"),
    }
}

#[inline(never)]
async fn dispatch_workbench_request_part_3(
    state: &RemoteRouterState,
    runtime: &RemoteWorkbenchRuntime,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    request: RemoteWorkbenchRequest,
) -> VibexResult<serde_json::Value> {
    match request {
        RemoteWorkbenchRequest::GitWorktreeContinueMerge(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.continue_merge(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeAbortMerge(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.abort_merge(request.request).await?;
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeArchivePreflight(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let preflight = source.archive_preflight(request.request).await?;
            serde_json::to_value(RemoteGitWorktreePreflightResponse { preflight })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeArchive(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.archive(request.request).await?;
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeRestorePreflight(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let preflight = source.restore_preflight(request.request).await?;
            serde_json::to_value(RemoteGitWorktreePreflightResponse { preflight })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeRestore(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.restore(request.request).await?;
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeDiscardPreflight(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let preflight = source.discard_preflight(request.request).await?;
            serde_json::to_value(RemoteGitWorktreePreflightResponse { preflight })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeDiscard(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id),
                correlation_id,
            )?;
            let source = remote_worktree_lifecycle(runtime)?;
            let record = source.discard(request.request).await?;
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteGitWorktreeOperationResponse { record })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeRenameBranch(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateGit,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let new_branch = request.new_branch.trim().to_string();
            if new_branch.is_empty() || new_branch.len() > 160 {
                return Err(VibexError::validation(
                    "remote_worktree_branch_invalid",
                    "worktree branch name must be non-empty and bounded",
                ));
            }
            let source = runtime.worktrees.as_ref().ok_or_else(|| {
                VibexError::validation(
                    "remote_worktree_read_unavailable",
                    "remote worktree snapshots are unavailable",
                )
            })?;
            let workspace_id = request.workspace_id.clone();
            let result = source
                .worktree_rename_branch(workspace_id.clone(), &new_branch)
                .await;
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::WorkspaceFile,
                workspace_id.as_str(),
                format!("Worktree branch rename: {}", workspace_id.as_str()),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            // The workspace's branch is part of its `ListWorkspaces` summary.
            state.catalog.record([CatalogChangeKind::Workspaces]);
            serde_json::to_value(RemoteGitWorktreeRenameBranchResponse { renamed: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::GitWorktreeSnapshot(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = runtime.worktrees.as_ref().ok_or_else(|| {
                VibexError::validation(
                    "remote_worktree_read_unavailable",
                    "remote worktree snapshots are unavailable",
                )
            })?;
            let snapshot = sanitize_remote_worktree_snapshot(
                source.worktree_snapshot(request.workspace_id).await?,
            );
            serde_json::to_value(RemoteGitWorktreeSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::TerminalList(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let terminals = terminal_list_for_workspace(runtime, &request.workspace_id)?;
            serde_json::to_value(RemoteTerminalListResponse { terminals })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::TerminalCreate(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateTerminal,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let root = workspace_root_for_id(runtime, &request.request.workspace_id)?;
            let terminal = runtime.terminals.create(root, request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Terminal,
                "terminal_create",
                "Terminal create".to_string(),
                terminal.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let terminal = terminal?;
            let conn = runtime.db_pool.open_migrated()?;
            TerminalSessionRepository::upsert(&conn, &terminal)?;
            serde_json::to_value(RemoteTerminalCreateResponse { terminal })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::TerminalSnapshot(request) => {
            authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let mut snapshot = runtime.terminals.snapshot(&request.terminal_id)?;
            let conn = runtime.db_pool.open_migrated()?;
            TerminalSessionRepository::upsert(&conn, &snapshot.session)?;
            keep_newest_terminal_output(&mut snapshot.chunks, REMOTE_TERMINAL_SNAPSHOT_MAX_BYTES);
            serde_json::to_value(RemoteTerminalSnapshotResponse { snapshot })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::TerminalWrite(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateTerminal,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let result = runtime.terminals.write(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Terminal,
                "terminal_write",
                format!("Terminal write: {}", request.request.terminal_id.as_str()),
                result.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            result?;
            serde_json::to_value(RemoteTerminalWriteResponse { written: true })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::TerminalResize(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateTerminal,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let terminal = runtime.terminals.resize(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Terminal,
                "terminal_resize",
                format!("Terminal resize: {}", request.request.terminal_id.as_str()),
                terminal.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let terminal = terminal?;
            let conn = runtime.db_pool.open_migrated()?;
            TerminalSessionRepository::upsert(&conn, &terminal)?;
            serde_json::to_value(RemoteTerminalResizeResponse { terminal })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::TerminalSwitchShell(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateTerminal,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let terminal = runtime.terminals.switch_shell(&request.request);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Terminal,
                "terminal_switch_shell",
                format!(
                    "Terminal switch shell: {}",
                    request.request.terminal_id.as_str()
                ),
                terminal.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let terminal = terminal?;
            let conn = runtime.db_pool.open_migrated()?;
            TerminalSessionRepository::upsert(&conn, &terminal)?;
            serde_json::to_value(vibex_core::RemoteTerminalSwitchShellResponse { terminal })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::ProjectPortExportStart(request) => {
            project_port::export_start(runtime, request, request_id, correlation_id)
        }
        RemoteWorkbenchRequest::ProjectPortExportStatus(request) => {
            project_port::export_status(runtime, request, request_id, correlation_id)
        }
        RemoteWorkbenchRequest::ProjectPortDownloadChunk(request) => {
            project_port::download_chunk(runtime, request, request_id, correlation_id)
        }
        RemoteWorkbenchRequest::ProjectPortRelease(request) => {
            project_port::release(runtime, request, request_id, correlation_id)
        }
        RemoteWorkbenchRequest::TerminalKill(request) => {
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::MutateTerminal,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let terminal = runtime.terminals.kill(&request.terminal_id);
            audit_workbench_mutation(
                runtime,
                &auth,
                RemoteAuditTargetKind::Terminal,
                "terminal_kill",
                format!("Terminal kill: {}", request.terminal_id.as_str()),
                terminal.is_ok(),
                Some(request_id),
                correlation_id,
            )?;
            let terminal = terminal?;
            let conn = runtime.db_pool.open_migrated()?;
            TerminalSessionRepository::upsert(&conn, &terminal)?;
            serde_json::to_value(RemoteTerminalKillResponse { terminal })
                .map_err(remote_payload_encode_error)
        }
        RemoteWorkbenchRequest::BrowserRpc(request) => {
            let is_read = request.action.is_read_only();
            let action_name = request.action.action_name();
            let action_class = if is_read {
                RemoteActionClass::ReadProject
            } else {
                RemoteActionClass::MutateTerminal
            };
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.browser_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "remote_browser_unavailable",
                    "embedded browser is not available on this service",
                )
            })?;
            let result = source.execute(request.action).await;
            if !is_read {
                audit_workbench_mutation(
                    runtime,
                    &auth,
                    RemoteAuditTargetKind::System,
                    "browser_rpc",
                    format!("Remote browser action: {action_name}"),
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteWorkbenchRequest::ComputerRpc(request) => {
            let is_read = request.action.is_read_only();
            let action_name = request.action.action_name();
            let action_class = if is_read {
                RemoteActionClass::ReadProject
            } else {
                RemoteActionClass::MutateTerminal
            };
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.computer_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "computer_use_unavailable",
                    "computer use is not available on this service",
                )
            })?;
            let result = source.execute(request.action).await;
            if !is_read {
                audit_workbench_mutation(
                    runtime,
                    &auth,
                    RemoteAuditTargetKind::System,
                    "computer_rpc",
                    format!("Remote computer action: {action_name}"),
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteWorkbenchRequest::OfficeRpc(request) => {
            let is_read = request.action.is_read_only();
            let requires_mutation_grant = request.action.requires_file_mutation_grant();
            let action_name = request.action.action_name();
            let action_class = if requires_mutation_grant {
                RemoteActionClass::MutateFile
            } else {
                RemoteActionClass::ReadProject
            };
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.office_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "office_unavailable",
                    "Office document runtime is not available on this service",
                )
            })?;
            let result = source.execute(request.action).await;
            if !is_read {
                audit_workbench_mutation(
                    runtime,
                    &auth,
                    RemoteAuditTargetKind::System,
                    "office_rpc",
                    format!("Remote office action: {action_name}"),
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteWorkbenchRequest::PdfRpc(request) => {
            let _auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.pdf_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "pdf_unavailable",
                    "Paged PDF runtime is not available on this service",
                )
            })?;
            source.execute(request.action).await
        }
        RemoteWorkbenchRequest::DataRpc(request) => {
            let is_read = request.action.is_read_only();
            let requires_mutation_grant = request.action.requires_file_mutation_grant();
            let action_name = request.action.action_name();
            let action_class = if requires_mutation_grant {
                RemoteActionClass::MutateFile
            } else {
                RemoteActionClass::ReadProject
            };
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.data_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "data_unavailable",
                    "Structured data workbench runtime is not available on this service",
                )
            })?;
            let result = source.execute(request.action).await;
            if !is_read {
                audit_workbench_mutation(
                    runtime,
                    &auth,
                    RemoteAuditTargetKind::System,
                    "data_rpc",
                    format!("Remote data action: {action_name}"),
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteWorkbenchRequest::ArchiveRpc(request) => {
            let is_read = request.action.is_read_only();
            let action_label = request.action.label();
            let action_class = if is_read {
                RemoteActionClass::ReadProject
            } else {
                RemoteActionClass::MutateFile
            };
            let auth = authorize_workbench_action(
                runtime,
                request.auth,
                action_class,
                Some(request_id.clone()),
                correlation_id.clone(),
            )?;
            let source = state.archive_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "archive_unavailable",
                    "Archive workbench runtime is not available on this service",
                )
            })?;
            let result = source.execute(request.action).await;
            if !is_read {
                audit_workbench_mutation(
                    runtime,
                    &auth,
                    RemoteAuditTargetKind::System,
                    "archive_rpc",
                    format!("Remote archive action: {action_label}"),
                    result.is_ok(),
                    Some(request_id),
                    correlation_id,
                )?;
            }
            result
        }
        RemoteWorkbenchRequest::MediaRpc(request) => {
            let _auth = authorize_workbench_action(
                runtime,
                request.auth,
                RemoteActionClass::ReadProject,
                Some(request_id),
                correlation_id,
            )?;
            let source = state.media_source.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "media_unavailable",
                    "Native media workbench runtime is not available on this service",
                )
            })?;
            source.execute(request.action).await
        }
        _ => unreachable!("dispatch_workbench_request routed an unexpected variant"),
    }
}

fn remote_worktree_lifecycle(
    runtime: &RemoteWorkbenchRuntime,
) -> VibexResult<&Arc<dyn RemoteWorktreeLifecycleSource>> {
    runtime.worktree_lifecycle.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_worktree_lifecycle_unavailable",
            "managed worktree lifecycle is not available on this service",
        )
    })
}

fn authorize_workbench_action(
    runtime: &RemoteWorkbenchRuntime,
    proof: RemoteAuthProof,
    action: RemoteActionClass,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<RemoteAuthContext> {
    let conn = runtime.db_pool.open_migrated()?;
    RemoteTrustService::authorize_request(&conn, proof, action, request_id, correlation_id)
}

fn authorize_provider_action(
    runtime: &RemoteProviderRuntime,
    proof: RemoteAuthProof,
    action: RemoteActionClass,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<RemoteAuthContext> {
    let conn = runtime.db_pool.open_migrated()?;
    RemoteTrustService::authorize_request(&conn, proof, action, request_id, correlation_id)
}

fn agent_install_source(
    state: &RemoteRouterState,
) -> VibexResult<&Arc<dyn RemoteAgentInstallSource>> {
    state.agent_install.as_ref().ok_or_else(|| {
        VibexError::capability(
            "remote_agent_install_unavailable",
            "managed Agent installation is not available on this service",
        )
    })
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct VerifiedSchemaKey {
    path: PathBuf,
    #[cfg(unix)]
    file_id: Option<(u64, u64)>,
}

#[cfg(test)]
impl VerifiedSchemaKey {
    fn for_path(path: &Path) -> Self {
        #[cfg(unix)]
        let file_id = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(path)
                .ok()
                .map(|meta| (meta.dev(), meta.ino()))
        };
        Self {
            path: path.to_path_buf(),
            #[cfg(unix)]
            file_id,
        }
    }
}

#[cfg(test)]
fn verified_schema_keys() -> &'static std::sync::Mutex<std::collections::HashSet<VerifiedSchemaKey>>
{
    static VERIFIED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashSet<VerifiedSchemaKey>>,
    > = std::sync::OnceLock::new();
    VERIFIED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

#[cfg(test)]
fn open_migrated_database(path: &Path) -> VibexResult<DbConnection> {
    let mut conn = open_database(path)?;
    let key = VerifiedSchemaKey::for_path(path);
    #[cfg(unix)]
    let cacheable = key.file_id.is_some();
    #[cfg(not(unix))]
    let cacheable = true;

    let already_verified = cacheable
        && verified_schema_keys()
            .lock()
            .map(|keys| keys.contains(&key))
            .unwrap_or(false);
    if !already_verified {
        apply_migrations(&mut conn)?;
        if cacheable && let Ok(mut keys) = verified_schema_keys().lock() {
            keys.insert(key);
        }
    }
    Ok(conn)
}

fn canonical_workspace_root(root_path: &str) -> VibexResult<PathBuf> {
    let root = PathBuf::from(root_path);
    if !root.exists() {
        return Err(VibexError::validation(
            "workspace_root_missing",
            "workspace root does not exist",
        )
        .with_diagnostic("path", root.display().to_string()));
    }
    if !root.is_dir() {
        return Err(VibexError::validation(
            "workspace_root_not_directory",
            "workspace root must be a directory",
        )
        .with_diagnostic("path", root.display().to_string()));
    }
    root.canonicalize().map_err(|err| {
        VibexError::storage(
            "workspace_root_canonicalize_failed",
            "failed to resolve workspace root",
        )
        .with_diagnostic("path", root.display().to_string())
        .with_diagnostic("error", err.to_string())
    })
}

fn workspace_root_for_id(
    runtime: &RemoteWorkbenchRuntime,
    workspace_id: &WorkspaceId,
) -> VibexResult<PathBuf> {
    let conn = runtime.db_pool.open_migrated()?;
    workspace_root(&conn, workspace_id)
}

fn workspace_root(conn: &DbConnection, workspace_id: &WorkspaceId) -> VibexResult<PathBuf> {
    let (_project, workspace) = WorkspaceRepository::get(conn, workspace_id)?
        .ok_or_else(|| VibexError::validation("workspace_not_found", "workspace was not found"))?;
    Ok(PathBuf::from(workspace.root_path))
}

fn file_service_for_workspace(
    db_pool: &DbConnectionPool,
    workspace_id: &WorkspaceId,
) -> VibexResult<(PooledDbConnection, WorkspaceFileService)> {
    let conn = db_pool.open_migrated()?;
    let root = workspace_root(&conn, workspace_id)?;
    let service = WorkspaceFileService::new(root, workspace_id.clone())?;
    Ok((conn, service))
}

fn open_workspace_summary(
    runtime: &RemoteWorkbenchRuntime,
    request: OpenWorkspaceRequest,
) -> VibexResult<ProjectWorkspaceSummary> {
    let root = canonical_workspace_root(&request.root_path)?;
    let mut conn = runtime.db_pool.open_migrated()?;
    let (project, workspace) = WorkspaceRepository::ensure(
        &conn,
        &root,
        request.mode.unwrap_or(WorkspaceMode::CurrentCheckout),
    )?;
    workspace_summary(&mut conn, &runtime.terminals, project, workspace)
}

fn workspace_summary_for_list(
    terminals: &TerminalManager,
    agent_running_workspaces: &std::collections::HashSet<WorkspaceId>,
    pending_permission_workspaces: &std::collections::HashSet<WorkspaceId>,
    dirty_workspaces: &std::collections::HashSet<String>,
    project: vibex_core::ProjectRecord,
    workspace: vibex_core::WorkspaceRecord,
) -> VibexResult<ProjectWorkspaceSummary> {
    let agent_running = agent_running_workspaces.contains(&workspace.id);
    let pending_permission = pending_permission_workspaces.contains(&workspace.id);
    let terminal_running = terminals
        .list(&workspace.id)?
        .iter()
        .any(|session| session.status == TerminalStatus::Running);
    // Avoid spawning full `git status` subprocesses for every workspace while
    // listing workspaces: read `.git/HEAD` directly for the live branch and
    // reuse the last persisted dirty snapshot.
    let git_branch = vibex_git::current_branch_fast(&workspace.root_path);
    let git_dirty = dirty_workspaces.contains(workspace.id.as_str());
    Ok(ProjectWorkspaceSummary {
        project,
        workspace,
        aggregate_status: WorkspaceAggregateStatus {
            agent_running,
            terminal_running,
            pending_permission,
            git_dirty,
            sync_disconnected: false,
        },
        git_branch,
        git_dirty,
    })
}

fn workspace_summary(
    conn: &mut DbConnection,
    terminals: &TerminalManager,
    project: vibex_core::ProjectRecord,
    workspace: vibex_core::WorkspaceRecord,
) -> VibexResult<ProjectWorkspaceSummary> {
    let sessions = SessionRepository::list(conn, false)?;
    let agent_running = sessions.iter().any(|session| {
        session.workspace_id == workspace.id && session.state == AgentSessionState::Running
    });
    let pending_permission = sessions.iter().any(|session| {
        session.workspace_id == workspace.id && session.state == AgentSessionState::NeedsInput
    });
    let terminal_running = terminals
        .list(&workspace.id)?
        .iter()
        .any(|session| session.status == TerminalStatus::Running);
    let git_summary = vibex_git::status(workspace.id.clone(), &workspace.root_path).ok();
    if let Some(summary) = git_summary.as_ref() {
        persist_git_snapshot(conn, summary)?;
    }
    let git_dirty = git_summary.as_ref().is_some_and(|summary| summary.dirty);
    Ok(ProjectWorkspaceSummary {
        project,
        workspace,
        aggregate_status: WorkspaceAggregateStatus {
            agent_running,
            terminal_running,
            pending_permission,
            git_dirty,
            sync_disconnected: false,
        },
        git_branch: git_summary
            .as_ref()
            .and_then(|summary| summary.branch.clone()),
        git_dirty,
    })
}

fn persist_git_snapshot_for_status(
    runtime: &RemoteWorkbenchRuntime,
    status: &vibex_core::GitStatusSummary,
) -> VibexResult<()> {
    let conn = runtime.db_pool.open_migrated()?;
    persist_git_snapshot(&conn, status)
}

fn persist_git_snapshot(
    conn: &DbConnection,
    status: &vibex_core::GitStatusSummary,
) -> VibexResult<()> {
    GitSnapshotRepository::upsert(
        conn,
        &status.workspace_id,
        status.branch.as_deref(),
        status.short_commit.as_deref(),
        status.dirty,
        status.changes.len() as u32,
        status.captured_at_ms,
    )
}

fn git_status_for_workspace(
    runtime: &RemoteWorkbenchRuntime,
    workspace_id: &WorkspaceId,
) -> VibexResult<vibex_core::GitStatusSummary> {
    let root = workspace_root_for_id(runtime, workspace_id)?;
    let status = vibex_git::status(workspace_id.clone(), root)?;
    persist_git_snapshot_for_status(runtime, &status)?;
    Ok(status)
}

#[allow(clippy::too_many_arguments)]
fn git_mutation_status<F>(
    runtime: &RemoteWorkbenchRuntime,
    proof: RemoteAuthProof,
    workspace_id: WorkspaceId,
    operation: &'static str,
    summary: String,
    request_id: RequestId,
    correlation_id: Option<vibex_core::CorrelationId>,
    mutate: F,
) -> VibexResult<serde_json::Value>
where
    F: FnOnce(PathBuf) -> VibexResult<vibex_core::GitStatusSummary>,
{
    let auth = authorize_workbench_action(
        runtime,
        proof,
        RemoteActionClass::MutateGit,
        Some(request_id.clone()),
        correlation_id.clone(),
    )?;
    let root = workspace_root_for_id(runtime, &workspace_id)?;
    let status = mutate(root);
    audit_workbench_mutation(
        runtime,
        &auth,
        RemoteAuditTargetKind::Git,
        operation,
        summary,
        status.is_ok(),
        Some(request_id),
        correlation_id,
    )?;
    let status = status?;
    persist_git_snapshot_for_status(runtime, &status)?;
    serde_json::to_value(RemoteGitStatusMutationResponse { status })
        .map_err(remote_payload_encode_error)
}

fn terminal_list_for_workspace(
    runtime: &RemoteWorkbenchRuntime,
    workspace_id: &WorkspaceId,
) -> VibexResult<Vec<vibex_core::TerminalSession>> {
    let conn = runtime.db_pool.open_migrated()?;
    let stored = TerminalSessionRepository::list(&conn, workspace_id)?;
    let live = runtime.terminals.list(workspace_id)?;
    let live_by_id: std::collections::HashMap<_, _> = live
        .iter()
        .map(|session| (session.id.clone(), session.clone()))
        .collect();
    let mut root = None;
    let mut visible = Vec::new();
    // A terminal-mode session's PTY belongs to that session, not to this list;
    // it is reachable over the session's own id instead. Listing it here would
    // put an Agent's terminal in a remote client's tab strip, where closing it
    // kills a process the tab does not own.
    let session_terminals = vibex_db::SessionTerminalRepository::terminal_ids(&conn)?;

    // A row that says `Running` with no PTY behind it is what an unclean
    // shutdown leaves: the process is gone, the record still claims it lives.
    // Only the newest is brought back; the rest are retired below so a client
    // is not handed a tab strip of shells that respawn on every listing.
    let ghosts = stored
        .iter()
        .filter(|session| {
            !session_terminals.contains(&session.id) && !live_by_id.contains_key(&session.id)
        })
        .filter(|session| terminal_session_should_restore(session))
        .map(|session| session.id.clone())
        .collect::<Vec<_>>();
    let revivable = ghosts
        .iter()
        .rev()
        .take(TERMINAL_RESTORE_LIMIT)
        .cloned()
        .collect::<Vec<_>>();

    for session in stored {
        if session_terminals.contains(&session.id) {
            continue;
        }
        if let Some(live_session) = live_by_id.get(&session.id) {
            TerminalSessionRepository::upsert(&conn, live_session)?;
            if terminal_session_visible(live_session) {
                visible.push(live_session.clone());
            }
        } else if revivable.contains(&session.id) {
            if root.is_none() {
                root = Some(workspace_root(&conn, workspace_id)?);
            }
            let restored = runtime.terminals.restore(
                root.as_ref().expect("terminal workspace root initialized"),
                session,
            )?;
            TerminalSessionRepository::upsert(&conn, &restored)?;
            visible.push(restored);
        } else if ghosts.contains(&session.id) {
            let retired = retire_terminal_session(session);
            TerminalSessionRepository::upsert(&conn, &retired)?;
        }
    }
    for session in live {
        if terminal_session_visible(&session)
            && !session_terminals.contains(&session.id)
            && !visible.iter().any(|stored| stored.id == session.id)
        {
            TerminalSessionRepository::upsert(&conn, &session)?;
            visible.push(session);
        }
    }
    Ok(visible)
}

/// How many persisted terminals a remote workspace brings back on its own.
const TERMINAL_RESTORE_LIMIT: usize = 1;

fn terminal_session_should_restore(session: &TerminalSession) -> bool {
    session.status == TerminalStatus::Running
}

/// A persisted terminal with no PTY behind it, marked as what it is.
fn retire_terminal_session(mut session: TerminalSession) -> TerminalSession {
    let now = unix_timestamp_ms();
    session.status = TerminalStatus::Killed;
    session.updated_at_ms = now;
    session.closed_at_ms.get_or_insert(now);
    session
}

fn terminal_session_visible(session: &TerminalSession) -> bool {
    session.status == TerminalStatus::Running
}

/// Run a blocking market operation without stalling the async dispatcher.
///
/// Market reads and installs perform network and file I/O with a deadline of
/// several seconds. The Provider dispatch is async, so running that inline would
/// hold one worker for the whole deadline and delay every other request sharing
/// it. `block_in_place` hands the worker's remaining tasks to another thread
/// first; on a runtime that cannot do that, the operation still runs, just
/// inline.
fn run_market_blocking<T, F>(operation: F) -> VibexResult<T>
where
    F: FnOnce() -> VibexResult<T>,
{
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(operation)
        }
        _ => operation(),
    }
}

/// Run a blocking provider probe or model-fetch operation on a blocking thread.
///
/// These operations construct `reqwest::blocking::Client`, whose internal Tokio
/// runtime panics if dropped on an async worker thread (including `current_thread`
/// runtimes where `block_in_place` cannot be used).
async fn run_provider_blocking<T, F>(operation: F) -> VibexResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> VibexResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| {
            remote_error(
                "provider_probe_task_failed",
                "the provider probe task did not complete",
            )
            .with_diagnostic("error", error.to_string())
        })?
}

#[allow(clippy::too_many_arguments)]
fn audit_workbench_mutation(
    runtime: &RemoteWorkbenchRuntime,
    auth: &RemoteAuthContext,
    target_kind: RemoteAuditTargetKind,
    target_id: impl Into<String>,
    summary: impl Into<String>,
    succeeded: bool,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<()> {
    let conn = runtime.db_pool.open_migrated()?;
    RemoteTrustService::insert_audit(
        &conn,
        Some(auth.device_id.clone()),
        if succeeded {
            RemoteAuditAction::MutationAllowed
        } else {
            RemoteAuditAction::MutationDenied
        },
        target_kind,
        Some(target_id.into()),
        if succeeded {
            RemoteAuditOutcome::Allowed
        } else {
            RemoteAuditOutcome::Failed
        },
        summary,
        request_id,
        correlation_id,
    )
}

fn audit_provider_mutation(
    runtime: &RemoteProviderRuntime,
    auth: &RemoteAuthContext,
    target_id: impl Into<String>,
    summary: impl Into<String>,
    succeeded: bool,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<()> {
    let conn = runtime.db_pool.open_migrated()?;
    RemoteTrustService::insert_audit(
        &conn,
        Some(auth.device_id.clone()),
        if succeeded {
            RemoteAuditAction::MutationAllowed
        } else {
            RemoteAuditAction::MutationDenied
        },
        RemoteAuditTargetKind::ProviderSettings,
        Some(target_id.into()),
        if succeeded {
            RemoteAuditOutcome::Allowed
        } else {
            RemoteAuditOutcome::Failed
        },
        summary,
        request_id,
        correlation_id,
    )
}

fn authorize_agent_action(
    manager: &AgentManager,
    proof: RemoteAuthProof,
    action: RemoteActionClass,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<RemoteAuthContext> {
    let conn = manager.database_pool().open_migrated()?;
    RemoteTrustService::authorize_request(&conn, proof, action, request_id, correlation_id)
}

/// Resolves the authoritative origin instance ID for an authenticated remote
/// peer device so inbound federation envelopes can never spoof another peer.
pub(crate) fn resolve_verified_peer_origin(
    manager: &AgentManager,
    auth: &RemoteAuthContext,
) -> String {
    resolve_verified_peer_origin_from_pool(manager.database_pool(), auth)
}

pub(crate) fn resolve_verified_peer_origin_from_pool(
    db_pool: &DbConnectionPool,
    auth: &RemoteAuthContext,
) -> String {
    let device_id_str = auth.device_id.as_str();
    if let Ok(conn) = db_pool.open_migrated()
        && let Ok(peers) = vibex_db::PeerInstanceRepository::list(&conn, false)
        && let Some(peer) = peers.into_iter().find(|peer| {
            peer.enabled
                && (peer.credential_ref == device_id_str || peer.server_id == device_id_str)
        })
    {
        return peer.instance_id;
    }
    format!("peer:device:{device_id_str}")
}

/// Returns whether a connected `PeerInstance` must be tenant-filtered on
/// `bot_events.v1` (always true for `PeerBotOnly`, or when the peer is
/// registered as `RestrictedPeer` / not registered as `SameOwner`).
#[cfg(test)]
pub(crate) fn peer_requires_colleague_event_isolation(
    database_path: Option<&std::path::Path>,
    auth: &RemoteAuthContext,
) -> bool {
    let pool = database_path.map(DbConnectionPool::new);
    peer_requires_colleague_event_isolation_with_pool(pool.as_ref(), auth)
}

pub(crate) fn peer_requires_colleague_event_isolation_with_pool(
    db_pool: Option<&DbConnectionPool>,
    auth: &RemoteAuthContext,
) -> bool {
    if auth.permission_level == RemoteDevicePermissionLevel::PeerBotOnly {
        return true;
    }
    if auth.device_role != RemoteDeviceRole::PeerInstance {
        return false;
    }
    let Some(db_pool) = db_pool else {
        return true;
    };
    let device_id_str = auth.device_id.as_str();
    if let Ok(conn) = db_pool.open_migrated()
        && let Ok(peers) = vibex_db::PeerInstanceRepository::list(&conn, false)
        && let Some(peer) = peers.into_iter().find(|peer| {
            peer.enabled
                && (peer.credential_ref == device_id_str || peer.server_id == device_id_str)
        })
    {
        return peer.trust_tier != vibex_core::PeerTrustTier::SameOwner;
    }
    true
}

/// Overwrites caller-supplied origin fields on inbound peer federation actions
/// using the gateway's verified authenticated peer origin.
fn stamp_verified_peer_origin(action: &mut vibex_core::RemoteBotAction, verified_origin: &str) {
    match action {
        vibex_core::RemoteBotAction::ReceivePeerCollaboration { request, envelope } => {
            envelope.origin_instance_id = verified_origin.to_string();
            request.from_instance_id = Some(verified_origin.to_string());
            if let Some(inner) = request.envelope.as_mut() {
                inner.origin_instance_id = verified_origin.to_string();
            }
        }
        vibex_core::RemoteBotAction::ReceivePeerCollaborationResult {
            origin_instance_id, ..
        } => {
            *origin_instance_id = Some(verified_origin.to_string());
        }
        vibex_core::RemoteBotAction::SendPeerNegotiationTurn {
            origin_instance_id, ..
        } => {
            *origin_instance_id = Some(verified_origin.to_string());
        }
        vibex_core::RemoteBotAction::ExecuteRemoteRoomTurn {
            host_instance_id,
            envelope,
            ..
        } => {
            *host_instance_id = verified_origin.to_string();
            envelope.origin_instance_id = verified_origin.to_string();
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn audit_agent_mutation(
    manager: &AgentManager,
    device_id: Option<DeviceId>,
    target_kind: RemoteAuditTargetKind,
    target_id: impl Into<String>,
    summary: impl Into<String>,
    succeeded: bool,
    request_id: Option<RequestId>,
    correlation_id: Option<vibex_core::CorrelationId>,
) -> VibexResult<()> {
    let conn = manager.database_pool().open_migrated()?;
    RemoteTrustService::insert_audit(
        &conn,
        device_id,
        if succeeded {
            RemoteAuditAction::MutationAllowed
        } else {
            RemoteAuditAction::MutationDenied
        },
        target_kind,
        Some(target_id.into()),
        if succeeded {
            RemoteAuditOutcome::Allowed
        } else {
            RemoteAuditOutcome::Failed
        },
        summary,
        request_id,
        correlation_id,
    )
}

async fn resolve_opaque_locator(
    manager: &AgentManager,
    notification_id: String,
    opaque_locator: String,
) -> VibexResult<RemoteDeepLinkResolution> {
    if notification_id.trim().is_empty()
        || notification_id.len() > 256
        || notification_id
            .chars()
            .any(|character| character.is_control())
        || opaque_locator.trim().is_empty()
        || opaque_locator.len() > 512
        || opaque_locator
            .chars()
            .any(|character| character.is_control())
    {
        return Err(VibexError::validation(
            "remote_deep_link_invalid",
            "opaque deep-link identifiers are invalid",
        ));
    }

    // The first resolver deliberately accepts only the server-issued session
    // id shape. The browser still treats this value as opaque; the PC is the
    // only side that interprets it and checks the authoritative session store.
    let Ok(session_id) = vibex_core::VibexSessionId::parse(opaque_locator) else {
        return Ok(RemoteDeepLinkResolution {
            notification_id,
            status: RemoteDeepLinkResolutionStatus::NotFound,
            session_id: None,
            permission_request_id: None,
        });
    };
    match manager.get_session(&session_id).await {
        Ok(session) if session.deleted_at_ms.is_none() => Ok(RemoteDeepLinkResolution {
            notification_id,
            status: RemoteDeepLinkResolutionStatus::Resolved,
            session_id: Some(session.id),
            permission_request_id: None,
        }),
        Ok(_) => Ok(RemoteDeepLinkResolution {
            notification_id,
            status: RemoteDeepLinkResolutionStatus::Expired,
            session_id: None,
            permission_request_id: None,
        }),
        Err(error) if error.code == "session_not_found" => Ok(RemoteDeepLinkResolution {
            notification_id,
            status: RemoteDeepLinkResolutionStatus::NotFound,
            session_id: None,
            permission_request_id: None,
        }),
        Err(error) => Err(error),
    }
}

/// Answers `CatchUp`: the items each cursor's session gained after it.
///
/// One byte budget covers the whole answer, not each cursor: a request naming
/// many sessions used to read a full page for every one of them. The budget is
/// the request's `max_bytes`, clamped to
/// [`vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES`];
/// the first page is always read, so an item larger than the budget still
/// arrives alone. A cursor the budget did not reach comes back unchanged, and
/// `has_more` tells the reader to ask again from `next_cursors`.
async fn catch_up_agent_timeline(
    manager: &AgentManager,
    request: RemoteAgentCatchUpRequest,
) -> VibexResult<RemoteAgentCatchUpResponse> {
    let limit = normalize_timeline_limit(request.limit);
    let budget = clamp_remote_read_bytes(request.max_bytes);
    let mut spent = 0_usize;
    let mut events = Vec::new();
    let mut next_cursors = Vec::with_capacity(request.cursors.len());
    let mut has_more = false;

    for cursor in request.cursors {
        if spent >= budget {
            has_more = true;
            next_cursors.push(cursor);
            continue;
        }
        let page = manager
            .fetch_timeline_remote(FetchTimelineRequest {
                session_id: cursor.session_id.clone(),
                after_sequence: Some(cursor.after_sequence),
                before_sequence: None,
                limit,
                max_turns: None,
                max_bytes: Some(u32::try_from(budget - spent).unwrap_or(u32::MAX).max(1)),
            })
            .await?;
        let mut after_sequence = cursor.after_sequence;
        for item in page.items {
            let bytes = item.payload.approximate_bytes();
            // Only the answer's first item may exceed the budget.
            if !events.is_empty() && spent.saturating_add(bytes) > budget {
                has_more = true;
                break;
            }
            spent = spent.saturating_add(bytes);
            after_sequence = after_sequence.max(item.sequence);
            events.push(remote_timeline_event(TimelineLiveEvent {
                session_id: item.session_id.clone(),
                sequence: item.sequence,
                item,
            })?);
        }
        has_more |= page.has_newer;
        next_cursors.push(RemoteAgentTimelineCursor {
            session_id: cursor.session_id,
            after_sequence,
        });
    }

    Ok(RemoteAgentCatchUpResponse {
        events,
        next_cursors,
        compacted: false,
        has_more: Some(has_more),
    })
}

/// A remote read's byte budget: what the reader asked for, never more than one
/// timeline page, and at least one byte (the "one item" rule does the rest).
fn clamp_remote_read_bytes(requested: Option<u32>) -> usize {
    requested
        .unwrap_or(vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES)
        .clamp(1, vibex_core::REMOTE_TIMELINE_PAGE_MAX_BYTES) as usize
}

fn timeline_items_bytes(items: &[vibex_core::TimelineItem]) -> usize {
    items
        .iter()
        .map(|item| item.payload.approximate_bytes())
        .fold(0, usize::saturating_add)
}

/// What a subscription's `event_replay_v1` replay found.
#[derive(Debug, Default)]
pub(crate) struct TimelineReplay {
    /// The missed items, oldest first per session, to send as live events.
    pub(crate) events: Vec<TimelineLiveEvent>,
    /// Some cursor could not be answered: its session is gone, its position is
    /// past the end of the stored timeline (the history was rewritten), or its
    /// backlog does not fit the replay budget. The client re-reads.
    pub(crate) out_of_range: bool,
}

/// Reads what a resubscribing client missed, all or nothing per session.
///
/// A session's backlog is replayed only when it fits what is left of the
/// shared budget whole ([`vibex_core::REMOTE_REPLAY_MAX_BYTES`] and
/// [`vibex_core::REMOTE_REPLAY_MAX_ITEMS`], both across every session): a
/// partial replay would leave the client holding a gap it cannot see. Anything else is out of range, and
/// the caller answers it with a resync, which is what every reconnect got
/// before.
pub(crate) async fn replay_agent_timelines(
    manager: &AgentManager,
    cursors: &[RemoteAgentTimelineCursor],
) -> TimelineReplay {
    let budget = vibex_core::REMOTE_REPLAY_MAX_BYTES as usize;
    let mut replay = TimelineReplay {
        out_of_range: cursors.len() > vibex_core::REMOTE_REPLAY_MAX_SESSIONS,
        ..TimelineReplay::default()
    };
    let mut spent = 0_usize;
    let mut seen = std::collections::HashSet::new();
    for cursor in cursors.iter().take(vibex_core::REMOTE_REPLAY_MAX_SESSIONS) {
        if !seen.insert(cursor.session_id.clone()) {
            continue;
        }
        let items_left = vibex_core::REMOTE_REPLAY_MAX_ITEMS
            .saturating_sub(u32::try_from(replay.events.len()).unwrap_or(u32::MAX));
        let after_sequence = cursor.after_sequence.max(0);
        let page = manager
            .fetch_timeline_remote(FetchTimelineRequest {
                session_id: cursor.session_id.clone(),
                after_sequence: Some(after_sequence),
                before_sequence: None,
                // One more than fits, so a backlog that does not fit shows.
                limit: items_left.saturating_add(1),
                max_turns: None,
                max_bytes: Some(
                    u32::try_from(budget.saturating_sub(spent))
                        .unwrap_or(u32::MAX)
                        .max(1),
                ),
            })
            .await;
        let Ok(page) = page else {
            replay.out_of_range = true;
            continue;
        };
        let bytes = timeline_items_bytes(&page.items);
        if page.has_newer
            || page.omitted.is_some()
            || page.items.len() > items_left as usize
            || spent.saturating_add(bytes) > budget
        {
            replay.out_of_range = true;
            continue;
        }
        if page.items.is_empty() {
            // Nothing new, or a position past the stored end: a client that
            // holds rows the runtime no longer has must not keep them.
            if timeline_end_sequence(manager, &cursor.session_id)
                .await
                .is_none_or(|end| end < after_sequence)
            {
                replay.out_of_range = true;
            }
            continue;
        }
        spent = spent.saturating_add(bytes);
        replay
            .events
            .extend(page.items.into_iter().map(|item| TimelineLiveEvent {
                session_id: item.session_id.clone(),
                sequence: item.sequence,
                item,
            }));
    }
    replay
}

/// The newest stored sequence of a session (zero for an empty timeline), or
/// `None` when the session cannot be read.
async fn timeline_end_sequence(
    manager: &AgentManager,
    session_id: &vibex_core::VibexSessionId,
) -> Option<i64> {
    let page = manager
        .fetch_timeline_remote(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: 1,
            max_turns: None,
            max_bytes: Some(1),
        })
        .await
        .ok()?;
    Some(page.end_sequence.unwrap_or(0))
}

/// The largest file a remote `FileRead` returns: the desktop editor's own
/// preview limit. A request without `max_bytes` keeps the 1 MiB default.
const REMOTE_FILE_READ_MAX_BYTES: u64 = 8 * 1024 * 1024;
const REMOTE_FILE_READ_DEFAULT_BYTES: u64 = 1024 * 1024;

fn remote_file_read_bytes(requested: Option<u64>) -> u64 {
    requested.map_or(REMOTE_FILE_READ_DEFAULT_BYTES, |bytes| {
        bytes.min(REMOTE_FILE_READ_MAX_BYTES)
    })
}

/// The most scrollback a remote `TerminalSnapshot` carries. The ring behind it
/// holds up to about 8 MiB; a client already starts from whatever sequence the
/// ring still has, and the live stream continues from `next_sequence`.
const REMOTE_TERMINAL_SNAPSHOT_MAX_BYTES: usize = 1024 * 1024;

/// Drops the oldest chunks until the rest fit `max_bytes`, always keeping the
/// newest one.
fn keep_newest_terminal_output(
    chunks: &mut Vec<vibex_core::TerminalOutputChunk>,
    max_bytes: usize,
) {
    let mut kept = 0_usize;
    let mut first = chunks.len();
    for (index, chunk) in chunks.iter().enumerate().rev() {
        kept = kept.saturating_add(chunk.data.len());
        if kept > max_bytes && first < chunks.len() {
            break;
        }
        first = index;
    }
    chunks.drain(..first);
}

/// Maximum total raw image bytes inlined into a single remote `FetchTimelineItem`
/// response (~13.3 MiB base64, safely under the 16 MiB Relay frame limit).
const MAX_REMOTE_INLINE_ITEM_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

fn remote_host_local_image_path_and_mime(
    attachment: &vibex_core::MessageAttachment,
) -> Option<(PathBuf, String)> {
    let mime = vibex_core::host_local_image_attachment_mime(attachment)
        .or_else(|| vibex_core::host_local_pasted_text_attachment_mime(attachment))?;
    let uri = attachment.uri.as_deref()?.trim();
    let path = if let Ok(url) = url::Url::parse(uri)
        && url.scheme().eq_ignore_ascii_case("file")
    {
        url.to_file_path().ok().or_else(|| {
            (uri.len() >= 7 && uri[..7].eq_ignore_ascii_case("file://"))
                .then(|| PathBuf::from(&uri[7..]))
        })?
    } else if uri.len() >= 7 && uri[..7].eq_ignore_ascii_case("file://") {
        PathBuf::from(&uri[7..])
    } else {
        PathBuf::from(uri)
    };
    Some((path, mime))
}

async fn read_bounded_async_bytes<R>(
    reader: R,
    remaining_budget: u64,
    initial_capacity: usize,
) -> Option<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt as _;

    let mut bytes = Vec::with_capacity(initial_capacity);
    tokio::io::AsyncReadExt::take(reader, remaining_budget.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    let byte_len = bytes.len() as u64;
    if byte_len == 0 || byte_len > remaining_budget {
        return None;
    }
    Some(bytes)
}

async fn read_bounded_remote_image_file(
    file: tokio::fs::File,
    remaining_budget: u64,
) -> Option<Vec<u8>> {
    let metadata = file.metadata().await.ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > remaining_budget {
        return None;
    }
    let initial_capacity = usize::try_from(metadata.len().min(remaining_budget)).unwrap_or(0);
    read_bounded_async_bytes(file, remaining_budget, initial_capacity).await
}

async fn open_non_symlink_regular_image_file(path: &Path) -> Option<tokio::fs::File> {
    let lstat = tokio::fs::symlink_metadata(path).await.ok()?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
        return None;
    }
    let file = tokio::fs::File::open(path).await.ok()?;
    let fstat = file.metadata().await.ok()?;
    if !fstat.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return None;
        }
    }
    Some(file)
}

fn needs_remote_tool_image_workspace_root(item: &vibex_core::TimelineItem) -> bool {
    match &item.payload {
        vibex_core::TimelinePayload::ToolCall(_)
        | vibex_core::TimelinePayload::FileOperation(_) => {
            let has_local_uri_block = item.payload.raw_extension().is_some_and(|extension| {
                extension.content_blocks.iter().any(|block| {
                    block.is_image_block()
                        && !block.has_inline_image_payload()
                        && block
                            .uri
                            .as_deref()
                            .is_some_and(|uri| !uri.trim().is_empty())
                })
            });
            has_local_uri_block
                || vibex_core::timeline_payload_image_read_reference(&item.payload).is_some()
        }
        _ => false,
    }
}

/// Replaces host-local image attachment paths on a `UserMessage` detail item
/// and populates image `content_blocks` on `ToolCall` / `FileOperation` image
/// reads so remote clients (SSH, LAN, Relay, mobile) can render pictures from
/// sessions created locally on the host.
async fn inline_remote_timeline_item_image_attachments(
    item: &mut vibex_core::TimelineItem,
    workspace_root: Option<&str>,
) {
    inline_remote_timeline_item_image_attachments_with_budget(
        item,
        workspace_root,
        MAX_REMOTE_INLINE_ITEM_IMAGE_BYTES,
    )
    .await;
}

async fn inline_remote_timeline_item_image_attachments_with_budget(
    item: &mut vibex_core::TimelineItem,
    workspace_root: Option<&str>,
    max_inline_bytes: u64,
) {
    use base64::Engine as _;

    match &mut item.payload {
        vibex_core::TimelinePayload::UserMessage(message) => {
            let existing_inline_raw_bytes: u64 = message
                .attachments
                .iter()
                .filter_map(|attachment| attachment.uri.as_deref().map(str::trim))
                .filter(|uri| uri.len() >= 5 && uri[..5].eq_ignore_ascii_case("data:"))
                .map(|uri| ((uri.len() as u64) * 3) / 4)
                .sum();
            let mut remaining_budget = max_inline_bytes.saturating_sub(existing_inline_raw_bytes);

            for attachment in message.attachments.iter_mut() {
                if remaining_budget == 0 {
                    break;
                }
                let Some((path, mime)) = remote_host_local_image_path_and_mime(attachment) else {
                    continue;
                };
                let Ok(file) = tokio::fs::File::open(&path).await else {
                    continue;
                };
                let Some(bytes) = read_bounded_remote_image_file(file, remaining_budget).await
                else {
                    continue;
                };
                let byte_len = bytes.len() as u64;
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                remaining_budget = remaining_budget.saturating_sub(byte_len);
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
        vibex_core::TimelinePayload::ToolCall(_)
        | vibex_core::TimelinePayload::FileOperation(_) => {
            inline_remote_tool_call_image_blocks(
                &mut item.payload,
                workspace_root,
                max_inline_bytes,
            )
            .await;
        }
        _ => {}
    }
}

async fn inline_remote_tool_call_image_blocks(
    payload: &mut vibex_core::TimelinePayload,
    workspace_root: Option<&str>,
    max_inline_bytes: u64,
) {
    use base64::Engine as _;

    let existing_inline_raw_bytes: u64 = payload.raw_extension().map_or(0, |extension| {
        extension
            .content_blocks
            .iter()
            .map(vibex_core::AgentEventContentBlock::estimated_inline_media_raw_bytes)
            .fold(0_u64, u64::saturating_add)
    });
    let mut remaining_budget = max_inline_bytes.saturating_sub(existing_inline_raw_bytes);

    // 1. Preserve existing inline image blocks and safely inline any host-local
    // URI references already present in `raw_extension.content_blocks`.
    if let Some(extension) = payload.raw_extension_mut() {
        for block in extension.content_blocks.iter_mut() {
            if remaining_budget == 0 {
                break;
            }
            if !block.is_image_block() || block.has_inline_image_payload() {
                continue;
            }
            let Some(raw_uri) = block
                .uri
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
            else {
                continue;
            };
            let Some((path, inferred_mime)) =
                vibex_core::resolve_local_image_read_path(raw_uri, workspace_root)
            else {
                continue;
            };
            let Some(file) = open_non_symlink_regular_image_file(&path).await else {
                continue;
            };
            let Some(bytes) = read_bounded_remote_image_file(file, remaining_budget).await else {
                continue;
            };
            let byte_len = bytes.len() as u64;
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            if encoded.len() > vibex_core::RAW_EVENT_MEDIA_DATA_LIMIT {
                continue;
            }
            remaining_budget = remaining_budget.saturating_sub(byte_len);
            if block
                .mime_type
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                block.mime_type = Some(inferred_mime.to_string());
            }
            block.data = Some(encoded);
            block.uri = None;
        }
    }

    let has_inline_image = payload.raw_extension().is_some_and(|extension| {
        extension
            .content_blocks
            .iter()
            .any(vibex_core::AgentEventContentBlock::has_inline_image_payload)
    });
    if has_inline_image || remaining_budget == 0 {
        return;
    }

    // 2. Host-local fallback for successful image reads (`read` / `view_file` /
    // `view_image` / `FileOperation(Read)`) whose `content_blocks` did not carry
    // inline image bytes.
    let Some(raw_ref) = vibex_core::timeline_payload_image_read_reference(payload) else {
        return;
    };
    let Some((path, mime)) = vibex_core::resolve_local_image_read_path(&raw_ref, workspace_root)
    else {
        return;
    };
    let Some(file) = open_non_symlink_regular_image_file(&path).await else {
        return;
    };
    let Some(bytes) = read_bounded_remote_image_file(file, remaining_budget).await else {
        return;
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    if encoded.len() > vibex_core::RAW_EVENT_MEDIA_DATA_LIMIT {
        return;
    }
    let label = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(mime)
        .to_string();

    let extension_slot = match payload {
        vibex_core::TimelinePayload::ToolCall(tool) => &mut tool.raw_extension,
        vibex_core::TimelinePayload::FileOperation(file) => &mut file.raw_extension,
        _ => return,
    };
    let extension = extension_slot.get_or_insert_with(|| {
        vibex_core::AgentEventRawExtension::new(
            Vec::new(),
            None,
            None,
            Vec::new(),
            std::collections::BTreeMap::new(),
            false,
        )
    });
    if let Some(existing_empty) = extension
        .content_blocks
        .iter_mut()
        .find(|block| block.is_image_block() && !block.has_inline_image_payload())
    {
        existing_empty.mime_type = Some(mime.to_string());
        existing_empty.data = Some(encoded);
        existing_empty.uri = None;
        if existing_empty.summary.trim().is_empty()
            || existing_empty.summary.eq_ignore_ascii_case("image")
            || existing_empty.summary.eq_ignore_ascii_case(mime)
        {
            existing_empty.summary = label;
        }
    } else {
        extension
            .content_blocks
            .push(vibex_core::AgentEventContentBlock::image_base64(label, mime, encoded).0);
    }
}

fn remote_timeline_event(mut event: TimelineLiveEvent) -> VibexResult<RemoteLiveEventEnvelope> {
    if matches!(
        event.item.payload,
        vibex_core::TimelinePayload::UserMessage(_)
    ) {
        event.item = event.item.into_remote_summary();
    }
    let sequence = u64::try_from(event.sequence).map_err(|_| {
        VibexError::new(
            ErrorCategory::Remote,
            "remote_agent_timeline_sequence_invalid",
            "Agent timeline sequence cannot be converted into a remote event sequence",
        )
    })?;
    let correlation_id = event.item.correlation_id.clone();
    let payload = serde_json::to_value(event).map_err(remote_payload_encode_error)?;

    Ok(RemoteLiveEventEnvelope {
        protocol_version: RemoteProtocolVersion::foundation(),
        event_id: EventId::new(),
        correlation_id,
        channel: RemoteLiveEventChannel::AgentSession,
        sequence,
        payload: Some(payload),
        emitted_at_ms: unix_timestamp_ms(),
    })
}

async fn session_timeline_preview(
    manager: &AgentManager,
    session_id: &vibex_core::VibexSessionId,
    limit: Option<u32>,
    max_bytes: Option<u32>,
) -> VibexResult<vibex_core::TimelinePage> {
    if limit == Some(0) {
        // This is an explicitly omitted preview, not an authoritative empty
        // history. Keep the response shape compatible with existing clients.
        return Ok(vibex_core::TimelinePage {
            session_id: session_id.clone(),
            items: Vec::new(),
            start_sequence: None,
            end_sequence: None,
            has_older: false,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        });
    }
    manager
        .fetch_timeline_remote(FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: normalize_timeline_limit(limit),
            max_turns: None,
            max_bytes: max_bytes.map(|bytes| bytes.max(1)),
        })
        .await
}

fn normalize_timeline_limit(limit: Option<u32>) -> u32 {
    limit.unwrap_or(50).clamp(1, 500)
}

fn validate_permission_resolution(request: &ResolvePermissionRequest) -> VibexResult<()> {
    if request.resolution.request_id != request.request_id
        || request.resolution.session_id != request.session_id
    {
        return Err(VibexError::validation(
            "remote_permission_resolution_invalid",
            "permission resolution must match the target session and request id",
        ));
    }
    Ok(())
}

fn validate_elicitation_resolution(request: &ResolveElicitationRequest) -> VibexResult<()> {
    request.validate()
}

fn remote_payload_encode_error(err: serde_json::Error) -> VibexError {
    VibexError::new(
        ErrorCategory::Remote,
        "remote_payload_encode_failed",
        "failed to encode remote payload",
    )
    .with_diagnostic("error", err.to_string())
}

fn unsupported_operation_response(request: RemoteRequestEnvelope) -> RemoteResponseEnvelope {
    let operation = serde_json::to_string(&request.operation).unwrap_or_else(|_| "unknown".into());
    RemoteResponseEnvelope::error(
        request.request_id,
        request.correlation_id,
        VibexError::capability(
            "remote_unsupported_operation",
            "remote operation is not supported by the foundation service",
        )
        .with_recovery_hint(
            "Upgrade the remote service or wait for the matching Phase 4 child task",
        )
        .with_diagnostic("operation", operation.trim_matches('"')),
    )
}

fn invalid_envelope_response() -> RemoteResponseEnvelope {
    RemoteResponseEnvelope::error(
        RequestId::new(),
        None,
        VibexError::validation(
            "remote_invalid_envelope",
            "remote frame is not a valid request envelope",
        )
        .with_recovery_hint("Send a JSON RemoteRequestEnvelope frame"),
    )
}

#[cfg(test)]
fn search_sessions_in_database(
    database_path: &Path,
    raw_query: &str,
    limit: u32,
) -> VibexResult<Vec<vibex_core::RemoteAgentSessionSearchHit>> {
    let pool = DbConnectionPool::new(database_path);
    search_sessions_in_database_with_pool(&pool, raw_query, limit)
}

fn search_sessions_in_database_with_pool(
    db_pool: &DbConnectionPool,
    raw_query: &str,
    limit: u32,
) -> VibexResult<Vec<vibex_core::RemoteAgentSessionSearchHit>> {
    let query = raw_query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|term| !term.is_empty())
        .take(8)
        .collect();
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let capped_limit = (limit.clamp(1, 80)) as usize;
    let conn = db_pool.open_migrated()?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT t.session_id, t.sequence, t.payload_json
             FROM agent_timeline_items t
             INNER JOIN agent_sessions s ON s.session_id = t.session_id
             WHERE s.deleted_at_ms IS NULL
               AND s.archived_at_ms IS NULL
               AND t.kind IN ('user_message', 'agent_message', 'tool_call', 'plan_update', 'command_output')
               AND INSTR(LOWER(t.payload_json), ?1) > 0
             ORDER BY s.updated_at_ms DESC, t.sequence DESC
             LIMIT 400",
        )
        .map_err(|err| VibexError::storage("session_search_query_failed", err.to_string()))?;
    let mut rows = stmt
        .query([terms[0].as_str()])
        .map_err(|err| VibexError::storage("session_search_query_failed", err.to_string()))?;
    let mut hits = Vec::new();
    let mut per_session_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    while let Some(row) = rows
        .next()
        .map_err(|err| VibexError::storage("session_search_query_failed", err.to_string()))?
    {
        let session_id_raw: String = row.get(0).unwrap_or_default();
        let sequence: i64 = row.get(1).unwrap_or(0);
        let payload_json: String = row.get(2).unwrap_or_default();
        if per_session_counts
            .get(&session_id_raw)
            .copied()
            .unwrap_or(0)
            >= 3
        {
            continue;
        }
        let Some(text) = extract_searchable_timeline_text(&payload_json) else {
            continue;
        };
        let lower = text.to_lowercase();
        if !terms.iter().all(|term| lower.contains(term.as_str())) {
            continue;
        }
        let Ok(session_id) = VibexSessionId::parse(session_id_raw.clone()) else {
            continue;
        };
        let snippet = build_search_hit_snippet(&text, &terms[0], 180);
        *per_session_counts.entry(session_id_raw).or_insert(0) += 1;
        hits.push(vibex_core::RemoteAgentSessionSearchHit {
            session_id,
            sequence,
            snippet,
        });
        if hits.len() >= capped_limit {
            break;
        }
    }
    Ok(hits)
}

fn extract_searchable_timeline_text(payload_json: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(payload_json).ok()?;
    let mut parts = Vec::new();
    for key in ["text", "content", "title", "summary", "command", "output"] {
        if let Some(s) = val.get(key).and_then(serde_json::Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
        }
    }
    if let Some(data) = val.get("data") {
        for key in ["text", "content", "title", "summary", "command", "output"] {
            if let Some(s) = data.get(key).and_then(serde_json::Value::as_str) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed);
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn build_search_hit_snippet(text: &str, first_term_lower: &str, max_chars: usize) -> String {
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = compact.to_lowercase();
    let start_char = lower
        .find(first_term_lower)
        .map(|byte_idx| lower[..byte_idx].chars().count().saturating_sub(36))
        .unwrap_or(0);
    let chars: Vec<char> = compact.chars().collect();
    let end_char = (start_char + max_chars).min(chars.len());
    let mut out: String = chars[start_char..end_char].iter().collect();
    if start_char > 0 {
        out.insert(0, '…');
    }
    if end_char < chars.len() {
        out.push('…');
    }
    out
}

fn stage_remote_attachment_chunk(
    database_path: &Path,
    upload_id: &str,
    filename: &str,
    offset: u64,
    total_bytes: u64,
    bytes_base64: &str,
) -> VibexResult<vibex_core::RemoteAgentStageAttachmentResponse> {
    use base64::Engine as _;
    use std::io::{Seek as _, SeekFrom, Write as _};

    const MAX_STAGED_ATTACHMENT_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_STAGED_CHUNK_BYTES: usize = 4 * 1024 * 1024;

    let clean_id = upload_id.trim();
    if clean_id.is_empty()
        || clean_id.len() > 64
        || !clean_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(VibexError::validation(
            "remote_attachment_upload_id_invalid",
            "attachment upload id contains invalid characters",
        ));
    }
    if total_bytes == 0 || total_bytes > MAX_STAGED_ATTACHMENT_BYTES || offset > total_bytes {
        return Err(VibexError::validation(
            "remote_attachment_size_invalid",
            "staged attachment size exceeds the 64 MiB limit or offset is out of range",
        ));
    }
    if bytes_base64.len() > MAX_STAGED_CHUNK_BYTES * 4 / 3 + 16 {
        return Err(VibexError::validation(
            "remote_attachment_chunk_too_large",
            "attachment upload chunk exceeds maximum frame budget",
        ));
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(bytes_base64.trim())
        .map_err(|_| {
            VibexError::validation(
                "remote_attachment_base64_invalid",
                "attachment chunk base64 could not be decoded",
            )
        })?;
    if decoded.len() > MAX_STAGED_CHUNK_BYTES
        || offset.saturating_add(decoded.len() as u64) > total_bytes
    {
        return Err(VibexError::validation(
            "remote_attachment_chunk_bounds_invalid",
            "attachment chunk exceeds declared total_bytes",
        ));
    }

    let safe_name: String = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    let safe_name = if safe_name.trim_matches('.').is_empty() {
        "attachment.bin".to_string()
    } else {
        safe_name
    };

    let home_dir = database_path.parent().ok_or_else(|| {
        VibexError::storage("remote_home_unavailable", "runtime home unavailable")
    })?;
    let stage_dir = home_dir.join("staged-attachments");
    std::fs::create_dir_all(&stage_dir)
        .map_err(|err| VibexError::storage("remote_attachment_dir_failed", err.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&stage_dir, std::fs::Permissions::from_mode(0o700));
    }
    let target_path = stage_dir.join(format!("{clean_id}-{safe_name}"));
    let mut file = if offset == 0 {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&target_path)
    } else {
        std::fs::OpenOptions::new()
            .create(false)
            .write(true)
            .open(&target_path)
    }
    .map_err(|err| VibexError::storage("remote_attachment_open_failed", err.to_string()))?;
    #[cfg(unix)]
    if offset == 0 {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|err| VibexError::storage("remote_attachment_seek_failed", err.to_string()))?;
    file.write_all(&decoded)
        .map_err(|err| VibexError::storage("remote_attachment_write_failed", err.to_string()))?;
    let canonical = target_path.canonicalize().unwrap_or(target_path);
    let remote_path = canonical.to_string_lossy().into_owned();
    let file_uri = url::Url::from_file_path(&canonical)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("file://{remote_path}"));
    Ok(vibex_core::RemoteAgentStageAttachmentResponse {
        remote_path,
        file_uri,
        written_bytes: offset + decoded.len() as u64,
    })
}

fn format_remote_workspace_code(
    workspace_root: &Path,
    relative_path: &str,
    language: Option<&str>,
    content: &str,
) -> VibexResult<String> {
    use std::io::{Read as _, Write as _};
    use std::process::{Command, Stdio};

    const MAX_FMT_BYTES: usize = 16 * 1024 * 1024;
    if content.len() > MAX_FMT_BYTES {
        return Err(VibexError::validation(
            "file_format_too_large",
            "file exceeds formatting size limit",
        ));
    }
    let lang = language
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if (lang == "json" || relative_path.to_ascii_lowercase().ends_with(".json"))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(content)
        && let Ok(mut pretty) = serde_json::to_string_pretty(&val)
    {
        pretty.push('\n');
        return Ok(pretty);
    }

    let file_arg = Path::new(relative_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file.txt")
        .to_string();
    let candidates: Vec<(&str, Vec<String>)> = match lang.as_str() {
        "rust" => vec![
            (
                "rustfmt",
                vec![
                    "--emit".into(),
                    "stdout".into(),
                    "--edition".into(),
                    "2024".into(),
                ],
            ),
            (
                "rustfmt",
                vec![
                    "--emit".into(),
                    "stdout".into(),
                    "--edition".into(),
                    "2021".into(),
                ],
            ),
        ],
        "typescript" | "tsx" | "javascript" | "jsx" | "css" | "scss" | "html" | "markdown"
        | "yaml" | "json" => vec![
            (
                "biome",
                vec![
                    "format".into(),
                    "--stdin-file-path".into(),
                    relative_path.to_string(),
                ],
            ),
            (
                "prettier",
                vec!["--stdin-filepath".into(), relative_path.to_string()],
            ),
        ],
        "go" => vec![("gofmt", vec![])],
        "python" => vec![
            (
                "ruff",
                vec![
                    "format".into(),
                    "--stdin-filename".into(),
                    relative_path.to_string(),
                    "-".into(),
                ],
            ),
            ("black", vec!["-q".into(), "-".into()]),
        ],
        "c" | "cpp" | "csharp" | "java" => vec![(
            "clang-format",
            vec![format!("--assume-filename={file_arg}")],
        )],
        "bash" | "sh" => vec![("shfmt", vec![])],
        "toml" => vec![("taplo", vec!["fmt".into(), "-".into()])],
        "zig" => vec![("zig", vec!["fmt".into(), "--stdin".into()])],
        _ => Vec::new(),
    };
    if candidates.is_empty() {
        return Err(VibexError::capability(
            "file_format_unsupported_language",
            "no formatter configured for this language on remote runtime",
        ));
    }

    let mut last_err = String::new();
    for (program, args) in candidates {
        let mut cmd = Command::new(program);
        cmd.args(&args)
            .current_dir(workspace_root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let Ok(mut child) = cmd.spawn() else {
            last_err = format!("formatter '{program}' is not installed on remote host");
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let bytes = content.as_bytes().to_vec();
            std::thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
            });
        }
        let mut out = Vec::new();
        let mut err_out = Vec::new();
        let stdout_handle = child.stdout.take().map(|mut s| {
            std::thread::spawn(move || {
                let _ = (&mut s).take(MAX_FMT_BYTES as u64).read_to_end(&mut out);
                out
            })
        });
        let stderr_handle = child.stderr.take().map(|mut s| {
            std::thread::spawn(move || {
                let _ = (&mut s).take(64 * 1024).read_to_end(&mut err_out);
                err_out
            })
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let stdout_bytes = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr_bytes = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if status.is_some_and(|st| st.success())
            && let Ok(formatted) = String::from_utf8(stdout_bytes)
        {
            return Ok(formatted);
        }
        last_err = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
    }
    Err(VibexError::process(
        "file_format_failed",
        if last_err.is_empty() {
            "remote code formatter failed".to_string()
        } else {
            last_err
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};

    /// A row left `Running` by a runtime that died has no process behind it.
    /// Restoring every one of them is what handed a phone client dozens of
    /// identical shells, each unusable, and each listing added to the pile.
    #[test]
    fn only_the_newest_ghost_terminal_is_restored() {
        let ghost = |status: TerminalStatus| TerminalSession {
            id: vibex_core::TerminalId::new(),
            workspace_id: WorkspaceId::new(),
            title: "终端".to_owned(),
            shell: "/bin/sh".to_owned(),
            cwd: "/tmp".to_owned(),
            rows: 24,
            cols: 80,
            status,
            created_at_ms: 1,
            updated_at_ms: 1,
            closed_at_ms: None,
        };
        assert!(terminal_session_should_restore(&ghost(
            TerminalStatus::Running
        )));
        // A shell that already ended is not a candidate, whatever it says.
        assert!(!terminal_session_should_restore(&ghost(
            TerminalStatus::Exited
        )));
        assert!(!terminal_session_should_restore(&ghost(
            TerminalStatus::Stale
        )));
        // Retiring says `Killed`, which is what stops it coming back.
        let retired = retire_terminal_session(ghost(TerminalStatus::Running));
        assert_eq!(retired.status, TerminalStatus::Killed);
        assert!(retired.closed_at_ms.is_some());
        assert!(!terminal_session_should_restore(&retired));
        assert_eq!(TERMINAL_RESTORE_LIMIT, 1);
    }

    use axum::http::{Request, StatusCode};
    use futures_util::SinkExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as ClientMessage;
    use tower::ServiceExt;
    use vibex_agent::{
        AgentManager, RuntimeBackendSnapshot, RuntimeLeaseTarget, RuntimeLifecycleBackend,
        RuntimeLifecycleConfig, RuntimeLifecycleService, RuntimeSweepReport,
    };
    use vibex_core::{
        AgentId, AgentSession, AttachRuntimeRequest, CancelAgentSessionRuntimeSwitchRequest,
        CorrelationId, DetachRuntimeRequest, FileReadRequest, FileWriteRequest, GitStageRequest,
        ProviderKind, RemoteAgentAttachRuntimeRequest, RemoteAgentAttachRuntimeResponse,
        RemoteAgentCancelRuntimeSwitchRequest, RemoteAgentCatchUpRequest,
        RemoteAgentCatchUpResponse, RemoteAgentDeepLinkResolveRequest,
        RemoteAgentDeepLinkResolveResponse, RemoteAgentDetachRuntimeRequest,
        RemoteAgentDetachRuntimeResponse, RemoteAgentRequest, RemoteAgentRuntimeOptionsRequest,
        RemoteAgentRuntimeOptionsResponse, RemoteAgentRuntimeSelectionRequest,
        RemoteAgentSendMessageRequest, RemoteAgentSessionListRequest,
        RemoteAgentSessionListResponse, RemoteAgentSetDesiredRuntimeRequest,
        RemoteAgentTimelineCursor, RemoteAuditListRequest, RemoteDeepLinkResolutionStatus,
        RemoteEnvelopeStatus, RemoteFileReadRequest, RemoteFileReadResponse,
        RemoteFileWriteRequest, RemoteGitStageRequest, RemoteHandshakeResponse,
        RemoteProviderHealthSummaryListRequest, RemoteProviderInjectionPreviewRequest,
        RemoteProviderProfileListRequest, RemoteProviderProfileListResponse, RemoteProviderRequest,
        RemoteProviderRunHealthProbesRequest, RemoteProviderRunHealthProbesResponse,
        RemoteTerminalWriteRequest, RemoteWorkbenchBrowseDirectoriesRequest,
        RemoteWorkbenchRequest, RuntimeAttachmentSnapshot, RuntimeAttachmentStatus,
        RuntimeClientId, RuntimeLeaseRole, RuntimeLeaseRoleCounts, RuntimeMaterializationStatus,
        RuntimeOptionAvailability, RuntimeProcessId, RuntimeProcessSnapshot,
        RuntimeSelectionInteraction, RuntimeSwitchId, SendAgentMessageRequest, SessionConfigValue,
        SessionRuntimeOption, SessionRuntimeOptionCatalog, SessionRuntimeSelection,
        SetDesiredAgentSessionRuntimeRequest, TerminalId, TerminalSession, TerminalStatus,
        TerminalWriteRequest, UserMessageDelivery, WorkspaceMode, unix_timestamp_ms,
    };
    use vibex_core::{
        ProviderHealthProbeKind, ProviderInjectionPreviewRequest, ProviderOptions,
        ProviderProfileCreateRequest, ProviderRunHealthProbesRequest,
    };
    use vibex_db::{
        RemoteAuditRepository, RemotePairingCodeRepository, SessionRepository,
        TerminalSessionRepository, TimelineRepository, WorkspaceRepository, apply_migrations,
        open_database,
    };

    struct TestRuntimeBackend {
        snapshot: Mutex<RuntimeBackendSnapshot>,
        materialize_calls: AtomicUsize,
    }

    struct TestRuntimeCatalogSource {
        catalog: SessionRuntimeOptionCatalog,
        calls: AtomicUsize,
        probes: AtomicUsize,
    }

    use vibex_core::{
        RemoteSidebarDropPosition, RemoteSidebarItemKind, RemoteSidebarItemRef,
        RemoteSidebarOrganizationMutateRequest, RemoteSidebarOrganizationRequest,
    };

    struct TestSidebarOrganizationSource {
        snapshot: Mutex<RemoteSidebarOrganizationSnapshot>,
        mutations: Mutex<Vec<RemoteSidebarOrganizationMutation>>,
    }

    impl TestSidebarOrganizationSource {
        fn new() -> Self {
            Self {
                snapshot: Mutex::new(RemoteSidebarOrganizationSnapshot {
                    revision: 4,
                    ..RemoteSidebarOrganizationSnapshot::default()
                }),
                mutations: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl RemoteSidebarOrganizationSource for TestSidebarOrganizationSource {
        async fn sidebar_organization(&self) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
            Ok(self.snapshot.lock().unwrap().clone())
        }

        async fn mutate_sidebar_organization(
            &self,
            mutation: RemoteSidebarOrganizationMutation,
            expected_revision: Option<u64>,
        ) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
            let mut snapshot = self.snapshot.lock().unwrap();
            if expected_revision.is_some_and(|revision| revision != snapshot.revision) {
                return Err(VibexError::validation(
                    "remote_sidebar_organization_stale_revision",
                    "stale",
                ));
            }
            self.mutations.lock().unwrap().push(mutation);
            snapshot.revision += 1;
            Ok(snapshot.clone())
        }
    }

    struct TestRuntimeProbeSource {
        record: Mutex<vibex_core::AgentRuntimeProbeRecord>,
        start_calls: AtomicUsize,
        get_calls: AtomicUsize,
        list_calls: AtomicUsize,
        cancel_calls: AtomicUsize,
        sensitive_execution_state: Vec<String>,
    }

    struct TestAgentAuthContextSource {
        context: vibex_core::AgentAuthContext,
        operation: vibex_core::AgentAuthenticationOperation,
        operation_calls: AtomicUsize,
        verify_calls: AtomicUsize,
        refresh_calls: AtomicUsize,
        auth_environment_updates: Mutex<Vec<String>>,
        sensitive_execution_state: Vec<String>,
    }

    struct TestWorktreeSnapshotSource {
        eligibility: vibex_core::GitProjectEligibility,
        snapshot: vibex_core::GitWorktreeLifecycleSnapshot,
    }

    impl TestRuntimeCatalogSource {
        fn new(session: &AgentSession) -> Self {
            let mut selection = remote_test_selection(session);
            selection.reasoning_effort = Some("high".to_string());
            selection.mode_id = Some("plan".to_string());
            Self {
                catalog: SessionRuntimeOptionCatalog {
                    revision: 9,
                    agents: Vec::new(),
                    auth_sources: Vec::new(),
                    options: vec![SessionRuntimeOption {
                        selection,
                        agent_label: "Codex".to_string(),
                        auth_source_label: "Work".to_string(),
                        model_label: "Mock Remote".to_string(),
                        reasoning_efforts: vec![SessionConfigValue {
                            value: "high".to_string(),
                            label: Some("High".to_string()),
                        }],
                        modes: vec![SessionConfigValue {
                            value: "plan".to_string(),
                            label: Some("Plan".to_string()),
                        }],
                        features: Vec::new(),
                        availability: RuntimeOptionAvailability::Available,
                        member_count: 1,
                        auto_routes: false,
                    }],
                },
                calls: AtomicUsize::new(0),
                probes: AtomicUsize::new(0),
            }
        }
    }

    impl TestRuntimeProbeSource {
        fn new() -> Self {
            let mut record = vibex_core::AgentRuntimeProbeRecord::requested(
                vibex_core::AgentRuntimeProbeId::new(),
                vibex_core::AgentRuntimeProbeRequest {
                    runtime_profile_id: vibex_core::AgentRuntimeProfileId::new(),
                    binding_id: Some(vibex_core::AgentModelProviderBindingId::new()),
                    workspace_key: "remote-probe-workspace".to_string(),
                    timeout_ms: vibex_core::MIN_PROBE_TIMEOUT_MS,
                    minimal_prompt: false,
                },
                AgentId::parse("codex").unwrap(),
                vibex_core::AcpAdapterId::parse("codex-acp").unwrap(),
                vibex_core::AgentProviderProjectionDescriptorId::parse(
                    vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID,
                )
                .unwrap(),
                "1".to_string(),
                1,
            )
            .unwrap();
            record.status = vibex_core::AgentRuntimeProbeStatus::Running;
            record.stage = vibex_core::AgentRuntimeProbeStage::InitializingAcp;
            record.facts = vec![
                vibex_core::AgentRuntimeProbeFact::passed(
                    vibex_core::AgentRuntimeProbeCapability::BinaryIdentity,
                ),
                vibex_core::AgentRuntimeProbeFact::passed(
                    vibex_core::AgentRuntimeProbeCapability::AcpHandshake,
                ),
            ];
            Self {
                record: Mutex::new(record),
                start_calls: AtomicUsize::new(0),
                get_calls: AtomicUsize::new(0),
                list_calls: AtomicUsize::new(0),
                cancel_calls: AtomicUsize::new(0),
                sensitive_execution_state: vec![
                    "runtime-probe-command-sentinel".to_string(),
                    "runtime-probe-secret-sentinel".to_string(),
                    "runtime-probe-overlay-content-sentinel".to_string(),
                    "native-session-runtime-probe-sentinel".to_string(),
                    "/home/runtime-probe-user".to_string(),
                    "/tmp/runtime-probe-private".to_string(),
                ],
            }
        }

        fn record(&self) -> vibex_core::AgentRuntimeProbeRecord {
            self.record.lock().unwrap().clone()
        }
    }

    impl TestAgentAuthContextSource {
        fn new() -> Self {
            let context = vibex_core::AgentAuthContext {
                id: vibex_core::AgentAuthContextId::new(),
                agent_id: AgentId::parse("codex").unwrap(),
                status: vibex_core::AgentAuthContextStatus::Authenticated,
                account_hint: Some("work account".to_string()),
                account_kind: None,
                plan_label: None,
                plan_tier: None,
                account_email: None,
                sign_in_expires_at_ms: None,
                verification_source: None,
                authenticated_via_method: Some("browser".to_string()),
                revision: 3,
                last_verified_at_ms: Some(10),
                created_at_ms: 1,
                updated_at_ms: 10,
            };
            let operation = vibex_core::AgentAuthenticationOperation {
                operation_id: vibex_core::AgentAuthenticationOperationId::new(),
                auth_context_id: context.id.clone(),
                expected_context_revision: context.revision,
                method_id: "browser".to_string(),
                state: vibex_core::AgentAuthenticationOperationState::AwaitingUser,
                error_code: None,
                created_at_ms: 11,
                updated_at_ms: 12,
                browser_handoff: None,
            };
            Self {
                context,
                operation,
                operation_calls: AtomicUsize::new(0),
                verify_calls: AtomicUsize::new(0),
                refresh_calls: AtomicUsize::new(0),
                auth_environment_updates: Mutex::new(Vec::new()),
                sensitive_execution_state: vec![
                    "auth-operation-command-sentinel".to_string(),
                    "auth-operation-env-value-sentinel".to_string(),
                    "/home/private-agent-auth-state".to_string(),
                ],
            }
        }

        fn mutation_result(&self) -> vibex_core::AgentAuthContextMutationResult {
            vibex_core::AgentAuthContextMutationResult {
                context: self.context.clone(),
                model_catalog: None,
                affected_session_ids: Vec::new(),
            }
        }
    }

    #[async_trait::async_trait]
    impl RemoteRuntimeOptionCatalogSource for TestRuntimeCatalogSource {
        async fn list_runtime_options(&self) -> VibexResult<SessionRuntimeOptionCatalog> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.catalog.clone())
        }

        async fn discover_agent_owned_model_catalog(
            &self,
            _agent_id: vibex_core::AgentId,
            _provider_profile_id: vibex_core::ProviderProfileId,
        ) -> VibexResult<Vec<vibex_core::ProviderConfiguredModel>> {
            Ok(Vec::new())
        }

        async fn probe_agent_runtime_options(
            &self,
            agent_id: vibex_core::AgentId,
        ) -> VibexResult<vibex_core::AgentRuntimeOptionProbeResult> {
            self.probes.fetch_add(1, Ordering::SeqCst);
            Ok(vibex_core::AgentRuntimeOptionProbeResult {
                probed_agent_ids: vec![agent_id],
                ..Default::default()
            })
        }
    }

    #[async_trait::async_trait]
    impl RemoteAgentAuthContextSource for TestAgentAuthContextSource {
        async fn update_agent_auth_environment(
            &self,
            request: vibex_core::AgentAuthEnvironmentUpdateRequest,
        ) -> VibexResult<vibex_core::ProviderProfile> {
            self.auth_environment_updates
                .lock()
                .map_err(|_| VibexError::process("test_lock_poisoned", "test lock is poisoned"))?
                .push(request.method_id.clone());
            Err(VibexError::capability(
                "test_provider_profile_unavailable",
                "the test source does not model provider profiles",
            ))
        }

        async fn list_auth_contexts(&self) -> VibexResult<Vec<vibex_core::AgentAuthContext>> {
            Ok(vec![self.context.clone()])
        }

        async fn list_auth_methods(
            &self,
            agent_id: AgentId,
        ) -> VibexResult<vibex_core::AgentAuthCatalog> {
            Ok(vibex_core::AgentAuthCatalog {
                agent_id,
                methods: Vec::new(),
                supports_logout: true,
                status: vibex_core::AgentAuthStatus::Authenticated,
                refreshed_at_ms: 10,
            })
        }

        async fn ensure_default_auth_context(
            &self,
            _agent_id: AgentId,
        ) -> VibexResult<vibex_core::AgentAuthContext> {
            Ok(self.context.clone())
        }

        async fn refresh_auth_methods(
            &self,
            agent_id: AgentId,
        ) -> VibexResult<vibex_core::AgentAuthCatalog> {
            Ok(vibex_core::AgentAuthCatalog {
                agent_id,
                methods: Vec::new(),
                supports_logout: true,
                status: vibex_core::AgentAuthStatus::Authenticated,
                refreshed_at_ms: 11,
            })
        }

        async fn authenticate_context(
            &self,
            _request: vibex_core::AgentAuthContextAuthenticateRequest,
        ) -> VibexResult<vibex_core::AgentAuthContextAuthenticateResult> {
            Err(VibexError::capability("test_auth_unused", "unused"))
        }

        async fn get_authentication_operation(
            &self,
            operation_id: vibex_core::AgentAuthenticationOperationId,
        ) -> VibexResult<vibex_core::AgentAuthenticationOperation> {
            assert_eq!(operation_id, self.operation.operation_id);
            self.operation_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.operation.clone())
        }

        async fn forward_auth_callback(
            &self,
            _request: vibex_core::AgentAuthCallbackForwardRequest,
        ) -> VibexResult<vibex_core::AgentAuthCallbackForwardResponse> {
            Err(VibexError::capability("test_auth_unused", "unused"))
        }

        async fn cancel_authentication(
            &self,
            _request: vibex_core::AgentAuthContextCancelAuthenticationRequest,
        ) -> VibexResult<vibex_core::AgentAuthContextMutationResult> {
            Err(VibexError::capability("test_auth_unused", "unused"))
        }

        async fn verify_context(
            &self,
            request: vibex_core::AgentAuthContextVerifyRequest,
        ) -> VibexResult<vibex_core::AgentAuthContextMutationResult> {
            assert_eq!(request.auth_context_id, self.context.id);
            self.verify_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.mutation_result())
        }

        async fn refresh_models(
            &self,
            request: vibex_core::AgentAuthContextRefreshModelsRequest,
        ) -> VibexResult<vibex_core::AgentAuthContextMutationResult> {
            assert_eq!(request.auth_context_id, self.context.id);
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            Err(VibexError::process(
                "test_auth_refresh_failed",
                "auth-token-sentinel /home/private-agent-state",
            ))
        }

        async fn logout_preview(
            &self,
            auth_context_id: vibex_core::AgentAuthContextId,
        ) -> VibexResult<vibex_core::AgentAuthContextLogoutPreview> {
            assert_eq!(auth_context_id, self.context.id);
            Ok(vibex_core::AgentAuthContextLogoutPreview {
                context: self.context.clone(),
                affected_session_ids: Vec::new(),
            })
        }

        async fn logout(
            &self,
            _request: vibex_core::AgentAuthContextLogoutRequest,
        ) -> VibexResult<vibex_core::AgentAuthContextMutationResult> {
            Ok(self.mutation_result())
        }
    }

    #[async_trait::async_trait]
    impl RemoteAgentRuntimeProbeSource for TestRuntimeProbeSource {
        async fn start_runtime_probe(
            &self,
            _request: vibex_core::AgentRuntimeProbeStartRequest,
        ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord> {
            self.start_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.record())
        }

        async fn get_runtime_probe(
            &self,
            probe_id: vibex_core::AgentRuntimeProbeId,
        ) -> VibexResult<Option<vibex_core::AgentRuntimeProbeRecord>> {
            self.get_calls.fetch_add(1, Ordering::SeqCst);
            let record = self.record();
            Ok((record.id == probe_id).then_some(record))
        }

        async fn list_runtime_probes(
            &self,
            request: vibex_core::AgentRuntimeProbeListRequest,
        ) -> VibexResult<Vec<vibex_core::AgentRuntimeProbeRecord>> {
            self.list_calls.fetch_add(1, Ordering::SeqCst);
            let record = self.record();
            Ok(request
                .runtime_profile_id
                .as_ref()
                .is_none_or(|profile_id| profile_id == &record.request.runtime_profile_id)
                .then_some(record)
                .into_iter()
                .collect())
        }

        async fn cancel_runtime_probe(
            &self,
            request: vibex_core::AgentRuntimeProbeCancelRequest,
        ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord> {
            self.cancel_calls.fetch_add(1, Ordering::SeqCst);
            let mut record = self.record.lock().unwrap();
            if record.id != request.probe_id || record.revision != request.expected_revision {
                return Err(VibexError::conflict(
                    "test_runtime_probe_revision_conflict",
                    "test runtime probe revision does not match",
                ));
            }
            record.set_cancel_requested(2);
            record.status = vibex_core::AgentRuntimeProbeStatus::Cancelled;
            record.stage = vibex_core::AgentRuntimeProbeStage::Completed;
            record.finished_at_ms = Some(2);
            Ok(record.clone())
        }
    }

    #[async_trait::async_trait]
    impl RemoteWorktreeSnapshotSource for TestWorktreeSnapshotSource {
        async fn worktree_eligibility(
            &self,
            _workspace_id: WorkspaceId,
        ) -> VibexResult<vibex_core::GitProjectEligibility> {
            Ok(self.eligibility.clone())
        }

        async fn worktree_snapshot(
            &self,
            _workspace_id: WorkspaceId,
        ) -> VibexResult<vibex_core::GitWorktreeLifecycleSnapshot> {
            Ok(self.snapshot.clone())
        }

        async fn worktree_rename_branch(
            &self,
            _workspace_id: WorkspaceId,
            _new_branch: &str,
        ) -> VibexResult<()> {
            Ok(())
        }
    }

    impl TestRuntimeBackend {
        fn attachment() -> RuntimeAttachmentSnapshot {
            RuntimeAttachmentSnapshot {
                binding_id: vibex_core::RuntimeBindingId::new(),
                process_id: RuntimeProcessId::new(),
                activation_generation: 0,
                status: RuntimeAttachmentStatus::Ready,
                last_event_sequence: 0,
                current_model: None,
                current_mode: None,
                config_options: Vec::new(),
                active_message: None,
                active_tool_calls: Vec::new(),
                pending_permissions: Vec::new(),
                active_terminal_count: 0,
                active_background_work_count: 0,
                lease_counts: RuntimeLeaseRoleCounts::default(),
                usage: None,
            }
        }

        fn new(materialized: bool) -> Self {
            Self {
                snapshot: Mutex::new(RuntimeBackendSnapshot {
                    materialization_status: if materialized {
                        RuntimeMaterializationStatus::Available
                    } else {
                        RuntimeMaterializationStatus::NotMaterialized
                    },
                    attachment: materialized.then(Self::attachment),
                }),
                materialize_calls: AtomicUsize::new(0),
            }
        }

        fn evict(&self) {
            *self.snapshot.lock().unwrap() = RuntimeBackendSnapshot {
                materialization_status: RuntimeMaterializationStatus::NotMaterialized,
                attachment: None,
            };
        }
    }

    #[async_trait::async_trait]
    impl RuntimeLifecycleBackend for TestRuntimeBackend {
        fn snapshot(
            &self,
            _session_id: &vibex_core::VibexSessionId,
        ) -> VibexResult<RuntimeBackendSnapshot> {
            Ok(self.snapshot.lock().unwrap().clone())
        }

        fn process_snapshot(
            &self,
            _process_id: &RuntimeProcessId,
        ) -> VibexResult<RuntimeProcessSnapshot> {
            Err(VibexError::process(
                "test_runtime_process_missing",
                "test runtime process snapshot is unavailable",
            ))
        }

        async fn materialize_owner(
            &self,
            _session_id: &vibex_core::VibexSessionId,
        ) -> VibexResult<RuntimeBackendSnapshot> {
            self.materialize_calls.fetch_add(1, Ordering::SeqCst);
            let next = RuntimeBackendSnapshot {
                materialization_status: RuntimeMaterializationStatus::Available,
                attachment: Some(Self::attachment()),
            };
            *self.snapshot.lock().unwrap() = next.clone();
            Ok(next)
        }

        async fn sweep(
            &self,
            _now_ms: i64,
            _protected_targets: &[RuntimeLeaseTarget],
        ) -> VibexResult<RuntimeSweepReport> {
            Ok(RuntimeSweepReport::default())
        }
    }

    #[tokio::test]
    async fn health_returns_disabled_status_with_protocol_version() {
        let response = build_default_disabled_router()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let health: RemoteHealthStatus = serde_json::from_slice(&body).unwrap();

        assert_eq!(health.status, RemoteHealthState::Disabled);
        assert_eq!(health.protocol_version, RemoteProtocolVersion::foundation());
    }

    #[tokio::test]
    async fn info_reports_safe_loopback_disabled_defaults() {
        let response = build_default_disabled_router()
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let info: RemoteServiceInfo = serde_json::from_slice(&body).unwrap();

        assert!(!info.remote_enabled);
        assert_eq!(info.bind_addr, "127.0.0.1:0");
        assert!(!info.public_listener_enabled);
    }

    #[tokio::test]
    async fn websocket_handshake_returns_metadata_and_preserves_ids() {
        let url = spawn_ws_server().await;
        let (mut client, _) = connect_async(url).await.unwrap();
        let correlation_id = CorrelationId::new();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::Handshake)
            .with_correlation_id(correlation_id.clone())
            .with_payload(serde_json::json!({
                "clientName": "test-web",
                "clientVersion": "0.0.0"
            }));
        let request_id = request.request_id.clone();

        client
            .send(ClientMessage::Text(
                serde_json::to_string(&request).unwrap().into(),
            ))
            .await
            .unwrap();

        let message = client.next().await.unwrap().unwrap();
        let response: RemoteResponseEnvelope =
            serde_json::from_str(message.into_text().unwrap().as_ref()).unwrap();
        let payload: RemoteHandshakeResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(response.request_id, request_id);
        assert_eq!(response.correlation_id, Some(correlation_id));
        assert_eq!(
            payload.protocol_version,
            RemoteProtocolVersion::foundation()
        );
        assert!(payload.capabilities.supports_auth);
        assert!(payload.capabilities.supports_pairing);
    }

    #[tokio::test]
    async fn websocket_unsupported_operation_returns_structured_error() {
        let url = spawn_ws_server().await;
        let (mut client, _) = connect_async(url).await.unwrap();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::Unsupported);
        let request_id = request.request_id.clone();

        client
            .send(ClientMessage::Text(
                serde_json::to_string(&request).unwrap().into(),
            ))
            .await
            .unwrap();

        let message = client.next().await.unwrap().unwrap();
        let response: RemoteResponseEnvelope =
            serde_json::from_str(message.into_text().unwrap().as_ref()).unwrap();
        let error = response.error.unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Error);
        assert_eq!(response.request_id, request_id);
        assert_eq!(error.code, "remote_unsupported_operation");
    }

    #[test]
    fn trust_service_pairs_authenticates_authorizes_and_revokes_device() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::ReadOnly,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let stored_pairing =
            RemotePairingCodeRepository::get_by_hash(&conn, &hash_secret(&created.pairing_code))
                .unwrap()
                .unwrap();
        assert_ne!(stored_pairing.code_hash, created.pairing_code);

        let claimed = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code.clone(),
                display_name: "Pixel".to_string(),
                public_key: Some("pubkey".to_string()),
            },
        )
        .unwrap();
        assert_ne!(
            RemoteDeviceRepository::get(&conn, &claimed.device.device_id)
                .unwrap()
                .unwrap()
                .auth_secret_hash,
            claimed.auth_token
        );

        let auth = RemoteTrustService::authenticate(
            &conn,
            RemoteAuthProof {
                device_id: claimed.device.device_id.clone(),
                auth_token: claimed.auth_token.clone(),
            },
        )
        .unwrap();
        assert_eq!(auth.permission_level, RemoteDevicePermissionLevel::ReadOnly);
        RemoteTrustService::authorize_action(
            &conn,
            &auth,
            RemoteActionClass::ReadProject,
            None,
            None,
        )
        .unwrap();
        let denied = RemoteTrustService::authorize_action(
            &conn,
            &auth,
            RemoteActionClass::MutateGit,
            Some(RequestId::new()),
            Some(CorrelationId::new()),
        )
        .unwrap_err();
        assert_eq!(denied.code, "remote_permission_denied");

        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(claimed.device.device_id.clone()),
                limit: Some(20),
            },
        )
        .unwrap();
        assert!(
            audits
                .iter()
                .any(|record| record.action == RemoteAuditAction::PermissionDenied)
        );
        assert!(
            audits
                .iter()
                .all(|record| !record.redacted_summary.contains(&claimed.auth_token))
        );

        RemoteTrustService::revoke_device(
            &conn,
            RemoteRevokeDeviceRequest {
                device_id: claimed.device.device_id.clone(),
                reason: Some("lost phone token secret".to_string()),
            },
        )
        .unwrap();
        let revoked = RemoteTrustService::authenticate(
            &conn,
            RemoteAuthProof {
                device_id: claimed.device.device_id,
                auth_token: claimed.auth_token,
            },
        )
        .unwrap_err();
        assert_eq!(revoked.code, "remote_device_revoked");
    }

    #[test]
    fn deleting_an_active_device_revokes_its_grant_before_removing_the_record() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: "Vibex Mobile".to_string(),
                public_key: Some("pubkey-delete".to_string()),
            },
        )
        .unwrap();
        let device_id = claimed.device.device_id.clone();

        let deleted = RemoteTrustService::delete_device(
            &conn,
            RemoteDeleteDeviceRequest {
                device_id: device_id.clone(),
                reason: Some("cleaned up the device list".to_string()),
            },
        )
        .unwrap();
        assert_eq!(deleted.device_id, device_id);
        assert!(
            RemoteDeviceRepository::get(&conn, &device_id)
                .unwrap()
                .is_none()
        );
        // The grant went with the record: the same token cannot re-authenticate
        // against a row that no longer exists.
        assert_eq!(
            RemoteTrustService::authenticate(
                &conn,
                RemoteAuthProof {
                    device_id: device_id.clone(),
                    auth_token: claimed.auth_token,
                },
            )
            .unwrap_err()
            .code,
            "remote_device_unknown"
        );

        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(20),
            },
        )
        .unwrap();
        assert!(
            audits
                .iter()
                .any(|record| record.action == RemoteAuditAction::DeviceRevoked)
        );
        let deletion = audits
            .iter()
            .find(|record| record.action == RemoteAuditAction::DeviceDeleted)
            .expect("deleting a device should be audited");
        assert_eq!(deletion.target_id.as_deref(), Some(device_id.as_str()));
        assert!(deletion.redacted_summary.contains("Vibex Mobile"));

        assert_eq!(
            RemoteTrustService::delete_device(
                &conn,
                RemoteDeleteDeviceRequest {
                    device_id,
                    reason: None,
                },
            )
            .unwrap_err()
            .code,
            "remote_device_unknown"
        );
    }

    #[test]
    fn restoring_a_revoked_device_reinstates_the_grant_it_already_holds() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: "Vibex Mobile".to_string(),
                public_key: Some("pubkey-restore".to_string()),
            },
        )
        .unwrap();
        let device_id = claimed.device.device_id.clone();
        RemoteTrustService::revoke_device(
            &conn,
            RemoteRevokeDeviceRequest {
                device_id: device_id.clone(),
                reason: Some("test revoke".to_string()),
            },
        )
        .unwrap();
        assert_eq!(
            RemoteDeviceRepository::get(&conn, &device_id)
                .unwrap()
                .unwrap()
                .detail
                .status,
            RemoteDeviceStatus::Revoked
        );

        // Restoring keeps the stored grant, so the credential the phone already
        // holds authenticates again without a second pairing.
        let restored = RemoteTrustService::restore_device(
            &conn,
            RemoteRestoreDeviceRequest {
                device_id: device_id.clone(),
                reason: Some("restored after review".to_string()),
            },
        )
        .expect("a revoked device restores");
        assert_eq!(restored.status, RemoteDeviceStatus::Active);
        assert_eq!(restored.revoked_at_ms, None);
        assert_eq!(restored.grant_revision, claimed.device.grant_revision + 1);
        assert!(
            RemoteTrustService::authenticate(
                &conn,
                RemoteAuthProof {
                    device_id: device_id.clone(),
                    auth_token: claimed.auth_token,
                },
            )
            .is_ok()
        );

        // Restoring an active device is not a second revoke undo: it must be
        // refused rather than silently moving the revision again.
        assert_eq!(
            RemoteTrustService::restore_device(
                &conn,
                RemoteRestoreDeviceRequest {
                    device_id,
                    reason: None,
                },
            )
            .unwrap_err()
            .code,
            "remote_device_not_revoked"
        );

        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(20),
            },
        )
        .unwrap();
        let restoration = audits
            .iter()
            .find(|record| record.action == RemoteAuditAction::DeviceRestored)
            .expect("restoring a device should be audited");
        assert!(restoration.redacted_summary.contains("Vibex Mobile"));
    }

    #[test]
    fn renaming_a_device_keeps_its_grant_and_is_audited() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: "Pixel 8".to_string(),
                public_key: Some("pubkey-rename".to_string()),
            },
        )
        .unwrap();
        let device_id = claimed.device.device_id.clone();

        let renamed = RemoteTrustService::rename_device(
            &conn,
            RemoteRenameDeviceRequest {
                device_id: device_id.clone(),
                display_name: "  Alice's phone  ".to_string(),
            },
        )
        .expect("a paired device renames");
        assert_eq!(renamed.display_name, "Alice's phone");
        // The grant the phone already holds must keep authenticating, or a
        // rename would silently force it to pair again.
        assert_eq!(renamed.grant_revision, claimed.device.grant_revision);
        assert!(
            RemoteTrustService::authenticate(
                &conn,
                RemoteAuthProof {
                    device_id: device_id.clone(),
                    auth_token: claimed.auth_token,
                },
            )
            .is_ok()
        );

        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(device_id.clone()),
                limit: Some(20),
            },
        )
        .unwrap();
        let rename = audits
            .iter()
            .find(|record| record.action == RemoteAuditAction::DeviceRenamed)
            .expect("renaming a device should be audited");
        assert!(rename.redacted_summary.contains("Alice's phone"));

        for display_name in ["   ", &"x".repeat(200), "dev\nbox"] {
            assert_eq!(
                RemoteTrustService::rename_device(
                    &conn,
                    RemoteRenameDeviceRequest {
                        device_id: device_id.clone(),
                        display_name: display_name.to_string(),
                    },
                )
                .unwrap_err()
                .code,
                "remote_display_name_invalid"
            );
        }
        assert_eq!(
            RemoteTrustService::rename_device(
                &conn,
                RemoteRenameDeviceRequest {
                    device_id: DeviceId::new(),
                    display_name: "ghost".to_string(),
                },
            )
            .unwrap_err()
            .code,
            "remote_device_unknown"
        );
    }

    #[test]
    fn renaming_the_runtime_publishes_the_stored_name_and_is_audited() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        // Until an operator renames it, the deployment's configured name is
        // what clients render.
        assert_eq!(
            RemoteTrustService::runtime_display_name(&conn, "dev").unwrap(),
            "dev"
        );
        assert_eq!(
            RemoteTrustService::rename_runtime(&conn, "  workstation  ").unwrap(),
            "workstation"
        );
        assert_eq!(
            RemoteTrustService::runtime_display_name(&conn, "dev").unwrap(),
            "workstation"
        );

        for display_name in ["", "   ", "dev\nbox", &"x".repeat(200)] {
            assert_eq!(
                RemoteTrustService::rename_runtime(&conn, display_name)
                    .unwrap_err()
                    .code,
                "remote_display_name_invalid"
            );
        }
        // A rejected rename leaves the stored name alone.
        assert_eq!(
            RemoteTrustService::runtime_display_name(&conn, "dev").unwrap(),
            "workstation"
        );

        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(20),
            },
        )
        .unwrap();
        let rename = audits
            .iter()
            .find(|record| record.action == RemoteAuditAction::RuntimeRenamed)
            .expect("renaming the runtime should be audited");
        assert!(rename.redacted_summary.contains("workstation"));
    }

    #[test]
    fn approve_only_devices_can_resolve_elicitation_with_dedicated_audit_target() {
        assert!(permission_allows(
            RemoteDevicePermissionLevel::ApproveOnly,
            RemoteActionClass::ResolveElicitation,
        ));
        assert!(!permission_allows(
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteActionClass::ResolveElicitation,
        ));
        assert_eq!(
            audit_target_for_action(RemoteActionClass::ResolveElicitation),
            RemoteAuditTargetKind::Elicitation
        );
    }

    #[test]
    fn agent_authentication_mutations_are_full_control_only_and_have_a_dedicated_target() {
        assert!(!permission_allows(
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteActionClass::MutateAgentAuthentication,
        ));
        assert!(!permission_allows(
            RemoteDevicePermissionLevel::ApproveOnly,
            RemoteActionClass::MutateAgentAuthentication,
        ));
        assert!(permission_allows(
            RemoteDevicePermissionLevel::FullControl,
            RemoteActionClass::MutateAgentAuthentication,
        ));
        assert_eq!(
            audit_target_for_action(RemoteActionClass::MutateAgentAuthentication),
            RemoteAuditTargetKind::AgentAuthentication
        );
    }

    #[test]
    fn compute_worker_codes_and_client_codes_bind_only_their_own_kind() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        let claim = |code: &str, name: &str, key: &str| RemoteClaimPairingCodeRequest {
            pairing_code: code.to_string(),
            display_name: name.to_string(),
            public_key: Some(key.to_string()),
        };

        // A worker code presented by a phone, desktop, or terminal is refused
        // and stays claimable.
        let worker_code =
            RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000)).unwrap();
        let stored = RemotePairingCodeRepository::get_by_hash(
            &conn,
            &hash_secret(&worker_code.pairing_code),
        )
        .unwrap()
        .unwrap();
        assert_eq!(stored.device_role, RemoteDeviceRole::ComputeWorker);
        let refused = RemoteTrustService::claim_pairing_code(
            &conn,
            claim(&worker_code.pairing_code, "Pixel", "phone-key"),
        )
        .unwrap_err();
        assert_eq!(refused.code, "remote_pairing_role_mismatch");
        assert_eq!(refused.category, ErrorCategory::Permission);
        assert!(
            RemotePairingCodeRepository::get_by_id(&conn, &worker_code.pairing.pairing_id)
                .unwrap()
                .unwrap()
                .pairing
                .claimed_at_ms
                .is_none(),
            "a refused claim must not consume the worker code"
        );
        assert!(
            RemoteDeviceRepository::find_by_public_key(&conn, "phone-key")
                .unwrap()
                .is_none()
        );

        let worker = RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            claim(&worker_code.pairing_code, "build-box", "worker-key"),
        )
        .unwrap();
        let worker_row = RemoteDeviceRepository::get(&conn, &worker.device.device_id)
            .unwrap()
            .unwrap();
        assert_eq!(worker_row.device_role, RemoteDeviceRole::ComputeWorker);

        // A client code presented by a worker is refused the same way.
        let client_code = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::FullControl,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let refused = RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            claim(&client_code.pairing_code, "build-box-2", "worker-key-2"),
        )
        .unwrap_err();
        assert_eq!(refused.code, "remote_pairing_role_mismatch");
        let client = RemoteTrustService::claim_pairing_code(
            &conn,
            claim(&client_code.pairing_code, "Pixel", "phone-key"),
        )
        .expect("the refused worker claim left the client code claimable");
        assert_eq!(
            RemoteDeviceRepository::get(&conn, &client.device.device_id)
                .unwrap()
                .unwrap()
                .device_role,
            RemoteDeviceRole::Client
        );

        let rejected = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(50),
            },
        )
        .unwrap()
        .into_iter()
        .filter(|audit| audit.action == RemoteAuditAction::PairingCodeRejected)
        .count();
        assert_eq!(rejected, 2, "both refused claims are audited");
    }

    #[test]
    fn identity_key_reuse_across_roles_neither_flips_nor_takes_over_a_device() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        let claim = |code: &str, name: &str, key: &str| RemoteClaimPairingCodeRequest {
            pairing_code: code.to_string(),
            display_name: name.to_string(),
            public_key: Some(key.to_string()),
        };
        let client_code = |conn: &vibex_db::DbConnection| {
            RemoteTrustService::create_pairing_code(
                conn,
                RemoteCreatePairingCodeRequest {
                    permission_level: RemoteDevicePermissionLevel::FullControl,
                    ttl_ms: Some(60_000),
                },
            )
            .unwrap()
        };

        let phone_code = client_code(&conn);
        let phone = RemoteTrustService::claim_pairing_code(
            &conn,
            claim(&phone_code.pairing_code, "Pixel", "phone-key"),
        )
        .unwrap();
        let worker_code =
            RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000)).unwrap();
        let worker = RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            claim(&worker_code.pairing_code, "build-box", "worker-key"),
        )
        .unwrap();

        // A worker code presented with the phone's identity key.
        let second_worker_code =
            RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000)).unwrap();
        let refused = RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            claim(&second_worker_code.pairing_code, "rogue", "phone-key"),
        )
        .unwrap_err();
        assert_eq!(refused.code, "remote_pairing_role_mismatch");
        // A client code presented with the worker's identity key.
        let second_client_code = client_code(&conn);
        let refused = RemoteTrustService::claim_pairing_code(
            &conn,
            claim(&second_client_code.pairing_code, "rogue", "worker-key"),
        )
        .unwrap_err();
        assert_eq!(refused.code, "remote_pairing_role_mismatch");

        // Neither row moved: same role, same grant, same name, and both
        // original credentials still authenticate.
        for (device, token, role, name) in [
            (
                &phone.device,
                &phone.auth_token,
                RemoteDeviceRole::Client,
                "Pixel",
            ),
            (
                &worker.device,
                &worker.auth_token,
                RemoteDeviceRole::ComputeWorker,
                "build-box",
            ),
        ] {
            let row = RemoteDeviceRepository::get(&conn, &device.device_id)
                .unwrap()
                .unwrap();
            assert_eq!(row.device_role, role);
            assert_eq!(row.detail.grant_revision, 1);
            assert_eq!(row.detail.display_name, name);
            let auth = RemoteTrustService::authenticate(
                &conn,
                RemoteAuthProof {
                    device_id: device.device_id.clone(),
                    auth_token: token.clone(),
                },
            )
            .unwrap();
            assert_eq!(auth.device_role, role);
        }
        assert_eq!(RemoteDeviceRepository::list(&conn).unwrap().len(), 2);
        // Both refused codes stay claimable by the kind they were minted for.
        for code in [&second_worker_code, &second_client_code] {
            assert!(
                RemotePairingCodeRepository::get_by_id(&conn, &code.pairing.pairing_id)
                    .unwrap()
                    .unwrap()
                    .pairing
                    .claimed_at_ms
                    .is_none()
            );
        }

        // Re-pairing with the same role still reuses the row.
        let re_paired = RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            claim(&second_worker_code.pairing_code, "build-box", "worker-key"),
        )
        .unwrap();
        assert_eq!(re_paired.device.device_id, worker.device.device_id);
        assert_eq!(re_paired.device.grant_revision, 2);
    }

    #[test]
    fn compute_worker_device_is_denied_every_action_class_at_full_control() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        let code =
            RemoteTrustService::create_compute_worker_pairing_code(&conn, Some(60_000)).unwrap();
        let worker = RemoteTrustService::claim_compute_worker_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: code.pairing_code,
                display_name: "build-box".to_string(),
                public_key: Some("worker-key".to_string()),
            },
        )
        .unwrap();
        let mut auth = RemoteTrustService::authenticate(
            &conn,
            RemoteAuthProof {
                device_id: worker.device.device_id.clone(),
                auth_token: worker.auth_token.clone(),
            },
        )
        .unwrap();
        assert_eq!(auth.device_role, RemoteDeviceRole::ComputeWorker);
        // Even a level that would grant everything to a client grants nothing
        // to a worker.
        auth.permission_level = RemoteDevicePermissionLevel::FullControl;
        for action in [
            RemoteActionClass::ReadProject,
            RemoteActionClass::ReadAgentSession,
            RemoteActionClass::ResolvePermission,
            RemoteActionClass::ResolveElicitation,
            RemoteActionClass::MutateAgentSession,
            RemoteActionClass::MutateAgentAuthentication,
            RemoteActionClass::MutateFile,
            RemoteActionClass::MutateGit,
            RemoteActionClass::MutateTerminal,
            RemoteActionClass::ReadProviderSettings,
            RemoteActionClass::MutateProviderSettings,
            RemoteActionClass::ReadDeviceManagement,
            RemoteActionClass::MutateDeviceManagement,
        ] {
            let denied =
                RemoteTrustService::authorize_action(&conn, &auth, action, None, None).unwrap_err();
            assert_eq!(denied.code, "remote_permission_denied", "{action:?}");
        }
    }

    #[test]
    fn peer_instance_device_is_scoped_and_origin_is_stamped_by_gateway() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();
        let code = RemoteTrustService::create_peer_instance_pairing_code(
            &conn,
            RemoteDevicePermissionLevel::FullControl,
            Some(60_000),
        )
        .unwrap();
        let peer = RemoteTrustService::claim_peer_instance_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: code.pairing_code,
                display_name: "gpu-box-01".to_string(),
                public_key: Some("peer-key-01".to_string()),
            },
        )
        .unwrap();
        let auth = RemoteTrustService::authenticate(
            &conn,
            RemoteAuthProof {
                device_id: peer.device.device_id.clone(),
                auth_token: peer.auth_token.clone(),
            },
        )
        .unwrap();
        assert_eq!(auth.device_role, RemoteDeviceRole::PeerInstance);

        for allowed in [
            RemoteActionClass::ReadProject,
            RemoteActionClass::ReadAgentSession,
            RemoteActionClass::ResolvePermission,
            RemoteActionClass::ResolveElicitation,
            RemoteActionClass::MutateAgentSession,
            RemoteActionClass::PeerBotCollaborate,
            RemoteActionClass::PeerDelegation,
        ] {
            RemoteTrustService::authorize_action(&conn, &auth, allowed, None, None)
                .unwrap_or_else(|err| panic!("expected {allowed:?} allowed: {err}"));
        }

        for denied in [
            RemoteActionClass::MutateAgentAuthentication,
            RemoteActionClass::MutateFile,
            RemoteActionClass::MutateGit,
            RemoteActionClass::MutateTerminal,
            RemoteActionClass::ReadProviderSettings,
            RemoteActionClass::MutateProviderSettings,
            RemoteActionClass::ReadDeviceManagement,
            RemoteActionClass::MutateDeviceManagement,
        ] {
            let err =
                RemoteTrustService::authorize_action(&conn, &auth, denied, None, None).unwrap_err();
            assert_eq!(err.code, "remote_permission_denied", "{denied:?}");
        }

        let from_bot = vibex_core::BotId::new();
        let to_bot = vibex_core::BotId::new();
        let mut action = vibex_core::RemoteBotAction::ReceivePeerCollaboration {
            request: Box::new(vibex_core::BotPeerCollaborationRequest {
                from_bot_id: from_bot.clone(),
                from_session_id: None,
                to_bot_id: to_bot.clone(),
                kind: vibex_core::BotPeerMessageKind::Consult,
                title: "Check".to_string(),
                message: "Ping".to_string(),
                item_id: None,
                prefer_steer: true,
                from_instance_id: Some("spoofed-instance".to_string()),
                to_instance_id: None,
                envelope: None,
            }),
            envelope: vibex_core::PeerCollaborationEnvelope::new_root(
                "trace-1".to_string(),
                "idem-1".to_string(),
                "spoofed-instance".to_string(),
                from_bot,
                "OriginBot".to_string(),
                vibex_core::BotInputAuthority::Owner,
                None,
            ),
        };
        stamp_verified_peer_origin(&mut action, "verified-peer-01");
        if let vibex_core::RemoteBotAction::ReceivePeerCollaboration { request, envelope } = action
        {
            assert_eq!(envelope.origin_instance_id, "verified-peer-01");
            assert_eq!(
                request.from_instance_id.as_deref(),
                Some("verified-peer-01")
            );
        } else {
            panic!("unexpected action variant");
        }
    }

    #[test]
    fn trust_service_rejects_invalid_and_expired_pairing_codes() {
        let mut conn = vibex_db::DbConnection::open_in_memory().unwrap();
        apply_migrations(&mut conn).unwrap();

        let invalid = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: "invalid-code".to_string(),
                display_name: "Phone".to_string(),
                public_key: None,
            },
        )
        .unwrap_err();
        assert_eq!(invalid.code, "remote_pairing_code_invalid");

        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level: RemoteDevicePermissionLevel::ApproveOnly,
                ttl_ms: Some(1),
            },
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let expired = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: "Phone".to_string(),
                public_key: None,
            },
        )
        .unwrap_err();
        assert_eq!(expired.code, "remote_pairing_code_expired");
    }

    #[derive(Default)]
    struct TestTeamService {
        reads: AtomicUsize,
        mutations: AtomicUsize,
        identities: Mutex<Vec<String>>,
    }

    impl TestTeamService {
        fn unexpected_mutation(&self) -> VibexError {
            self.mutations.fetch_add(1, Ordering::SeqCst);
            VibexError::capability("unexpected_team_mutation", "unexpected team mutation")
        }
    }

    #[async_trait]
    impl RemoteTeamService for TestTeamService {
        async fn team_snapshot(
            &self,
            _: vibex_core::TeamSnapshotRequest,
        ) -> VibexResult<vibex_core::TeamSnapshot> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Err(VibexError::capability(
                "team_read_reached",
                "team read reached the runtime",
            ))
        }
        async fn session_tree(
            &self,
            _: vibex_core::SessionTreeRequest,
        ) -> VibexResult<vibex_core::SessionTreePage> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(Default::default())
        }
        async fn send_message_with_mentions(
            &self,
            _: vibex_core::HumanAgentMessageRequest,
            _: String,
        ) -> VibexResult<Vec<vibex_core::TimelineItem>> {
            Err(self.unexpected_mutation())
        }
        async fn set_session_access(
            &self,
            request: vibex_core::SessionAccessRequest,
            _: String,
            identity: String,
        ) -> VibexResult<vibex_core::SessionAccessResult> {
            self.mutations.fetch_add(1, Ordering::SeqCst);
            self.identities.lock().unwrap().push(identity);
            Ok(vibex_core::SessionAccessResult {
                grantee_session_id: request.grantee_session_id,
                target_session_id: request.target_session_id,
                access: request.access,
                changed: true,
            })
        }
        async fn delegate_session(
            &self,
            _: vibex_core::HumanDelegationRequest,
            _: String,
            _: String,
        ) -> VibexResult<vibex_core::HumanDelegationResult> {
            Err(self.unexpected_mutation())
        }
        async fn control_team_task(
            &self,
            _: vibex_core::TeamTaskControlRequest,
            _: String,
            _: String,
        ) -> VibexResult<vibex_core::DelegationTaskView> {
            Err(self.unexpected_mutation())
        }
        async fn present_team(
            &self,
            _: vibex_core::TeamPresentationRequest,
            _: String,
            _: String,
        ) -> VibexResult<vibex_core::PresentationOutcome> {
            Err(self.unexpected_mutation())
        }
        async fn acknowledge_team_events(
            &self,
            _: vibex_core::TeamAcknowledgeRequest,
            _: String,
        ) -> VibexResult<usize> {
            Err(self.unexpected_mutation())
        }
    }

    #[tokio::test]
    async fn remote_team_reads_and_mutations_use_device_permissions_and_trusted_identity() {
        use vibex_core::VibexSessionId;
        use vibex_core::team::*;
        let (db_path, manager) = test_agent_manager("team-permissions");
        let session = create_mock_session(&manager, "Team permissions").await;
        let source = Arc::new(TestTeamService::default());
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_team_service(source.clone());
        assert!(dispatcher.supports_team());
        let router = build_router_with_dispatcher(dispatcher);
        for level in [
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteDevicePermissionLevel::ApproveOnly,
        ] {
            let auth = pair_device(&db_path, level, "Team reader");
            let tree = post_agent(
                router.clone(),
                RemoteAgentRequest::GetSessionTree(RemoteTeamReadRequest {
                    auth: auth.clone(),
                    request: SessionTreeRequest::default(),
                }),
            )
            .await;
            assert!(tree.error.is_none());
            let snapshot = post_agent(
                router.clone(),
                RemoteAgentRequest::GetTeamSnapshot(RemoteTeamReadRequest {
                    auth: auth.clone(),
                    request: TeamSnapshotRequest::new(session.id.clone()),
                }),
            )
            .await;
            assert_eq!(snapshot.error.unwrap().code, "team_read_reached");
            let target = VibexSessionId::new();
            let key = "team-request".to_string();
            let requests = vec![
                RemoteAgentRequest::SendMessageWithMentions(RemoteTeamMutationRequest {
                    auth: auth.clone(),
                    idempotency_key: key.clone(),
                    request: HumanAgentMessageRequest {
                        message: test_send_request(
                            &session,
                            "secret-reference",
                            "secret task text",
                        ),
                        mentions: vec![vibex_core::VibexUseMention::session(&target, None)],
                        side_chat_parent_session_id: None,
                        plugin_authoring_id: None,
                    },
                }),
                RemoteAgentRequest::SetSessionAccess(RemoteTeamMutationRequest {
                    auth: auth.clone(),
                    idempotency_key: key.clone(),
                    request: SessionAccessRequest {
                        grantee_session_id: session.id.clone(),
                        target_session_id: target,
                        access: SessionAccess::Control,
                    },
                }),
                RemoteAgentRequest::DelegateSession(RemoteTeamMutationRequest {
                    auth: auth.clone(),
                    idempotency_key: key.clone(),
                    request: HumanDelegationRequest::new(session.id.clone(), "secret task text"),
                }),
                RemoteAgentRequest::ControlTeamTask(RemoteTeamMutationRequest {
                    auth: auth.clone(),
                    idempotency_key: key.clone(),
                    request: TeamTaskControlRequest {
                        session_id: session.id.clone(),
                        task_id: vibex_core::AgentDelegationId::new(),
                        action: TeamTaskAction::Cancel { cascade: true },
                        expected_revision: Some(1),
                    },
                }),
                RemoteAgentRequest::PresentTeam(RemoteTeamMutationRequest {
                    auth: auth.clone(),
                    idempotency_key: key.clone(),
                    request: TeamPresentationRequest {
                        session_id: session.id.clone(),
                        group_ref: vibex_core::VibexUseRef::group(
                            vibex_core::SessionGroupId::new().as_str(),
                        ),
                        expected_revision: Some(1),
                        activation_policy: Default::default(),
                        focus_session_id: None,
                    },
                }),
                RemoteAgentRequest::AcknowledgeTeamEvents(RemoteTeamMutationRequest {
                    auth: auth.clone(),
                    idempotency_key: key,
                    request: TeamAcknowledgeRequest {
                        session_id: session.id.clone(),
                        event_ids: vec!["result".into()],
                    },
                }),
            ];
            for request in requests {
                let response = post_agent(router.clone(), request).await;
                assert_eq!(response.error.unwrap().code, "remote_permission_denied");
            }
        }
        assert_eq!(source.reads.load(Ordering::SeqCst), 4);
        assert_eq!(source.mutations.load(Ordering::SeqCst), 0);
        let auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Team controller",
        );
        let response = post_agent(
            router,
            RemoteAgentRequest::SetSessionAccess(RemoteTeamMutationRequest {
                auth: auth.clone(),
                idempotency_key: "trusted-access".into(),
                request: SessionAccessRequest {
                    grantee_session_id: session.id,
                    target_session_id: VibexSessionId::new(),
                    access: SessionAccess::Read,
                },
            }),
        )
        .await;
        assert!(response.error.is_none());
        assert_eq!(
            *source.identities.lock().unwrap(),
            vec![format!("human:device:{}", auth.device_id)]
        );
        let audits = RemoteAuditRepository::list(
            &open_database(&db_path).unwrap(),
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(100),
            },
        )
        .unwrap();
        assert!(
            audits
                .iter()
                .all(|record| !record.redacted_summary.contains("secret task text"))
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_agent_read_only_lists_sessions_and_catches_up_timeline() {
        let (db_path, manager) = test_agent_manager("read");
        let session = create_mock_session(&manager, "Remote read").await;
        append_mock_timeline(&manager, &session, "hello remote");
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router =
            build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager.clone());

        let list = post_agent(
            router.clone(),
            RemoteAgentRequest::ListSessions(RemoteAgentSessionListRequest {
                auth: auth.clone(),
                include_archived: Some(false),
                timeline_limit: Some(10),
            }),
        )
        .await;
        let list_payload: RemoteAgentSessionListResponse =
            serde_json::from_value(list.payload.unwrap()).unwrap();
        assert_eq!(list_payload.sessions.len(), 1);
        assert_eq!(list_payload.sessions[0].session.id, session.id);

        let deep_link = post_agent(
            router.clone(),
            RemoteAgentRequest::ResolveOpaqueLocator(RemoteAgentDeepLinkResolveRequest {
                auth: auth.clone(),
                notification_id: "notification-read".to_string(),
                opaque_locator: session.id.as_str().to_string(),
            }),
        )
        .await;
        let deep_link: RemoteAgentDeepLinkResolveResponse =
            serde_json::from_value(deep_link.payload.unwrap()).unwrap();
        assert_eq!(
            deep_link.resolution.status,
            RemoteDeepLinkResolutionStatus::Resolved
        );
        assert_eq!(deep_link.resolution.session_id.as_ref(), Some(&session.id));

        let missing = post_agent(
            router.clone(),
            RemoteAgentRequest::ResolveOpaqueLocator(RemoteAgentDeepLinkResolveRequest {
                auth: auth.clone(),
                notification_id: "notification-missing".to_string(),
                opaque_locator: "opaque-missing".to_string(),
            }),
        )
        .await;
        let missing: RemoteAgentDeepLinkResolveResponse =
            serde_json::from_value(missing.payload.unwrap()).unwrap();
        assert_eq!(
            missing.resolution.status,
            RemoteDeepLinkResolutionStatus::NotFound
        );
        assert!(missing.resolution.session_id.is_none());

        let catch_up = post_agent(
            router,
            RemoteAgentRequest::CatchUp(RemoteAgentCatchUpRequest {
                auth,
                cursors: vec![RemoteAgentTimelineCursor {
                    session_id: session.id.clone(),
                    after_sequence: 0,
                }],
                limit: Some(100),
                max_bytes: None,
            }),
        )
        .await;
        let catch_up_payload: RemoteAgentCatchUpResponse =
            serde_json::from_value(catch_up.payload.unwrap()).unwrap();
        assert!(!catch_up_payload.events.is_empty());
        assert_eq!(
            catch_up_payload.events[0].channel,
            RemoteLiveEventChannel::AgentSession
        );
        assert_eq!(
            catch_up_payload.next_cursors[0].session_id,
            session.id.clone()
        );
        assert!(catch_up_payload.next_cursors[0].after_sequence > 0);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_session_preview_limits_preserve_metadata_and_history_contracts() {
        let (db_path, manager) = test_agent_manager("preview-limits");
        let session = create_mock_session(&manager, "Remote previews").await;
        append_mock_timeline(&manager, &session, "history is fetched separately");
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router =
            build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager.clone());

        for (limit, expected_items) in [(None, 2), (Some(0), 0), (Some(1), 1), (Some(u32::MAX), 2)]
        {
            let list = post_agent(
                router.clone(),
                RemoteAgentRequest::ListSessions(RemoteAgentSessionListRequest {
                    auth: auth.clone(),
                    include_archived: Some(false),
                    timeline_limit: limit,
                }),
            )
            .await;
            let list: RemoteAgentSessionListResponse =
                serde_json::from_value(list.payload.unwrap()).unwrap();
            assert_eq!(list.sessions.len(), 1);
            assert_eq!(list.sessions[0].session.id, session.id);
            assert_eq!(list.sessions[0].session.title, session.title);
            assert_eq!(list.sessions[0].latest_timeline.items.len(), expected_items);

            let detail = post_agent(
                router.clone(),
                RemoteAgentRequest::GetSession(vibex_core::RemoteAgentSessionDetailRequest {
                    auth: auth.clone(),
                    session_id: session.id.clone(),
                    timeline_limit: limit,
                }),
            )
            .await;
            let detail: RemoteAgentSessionDetailResponse =
                serde_json::from_value(detail.payload.unwrap()).unwrap();
            assert_eq!(detail.session, list.sessions[0].session);
            assert_eq!(detail.latest_timeline, list.sessions[0].latest_timeline);
            if limit == Some(0) {
                assert_eq!(detail.latest_timeline.session_id, session.id);
                assert_eq!(detail.latest_timeline.start_sequence, None);
                assert_eq!(detail.latest_timeline.end_sequence, None);
            }
        }

        // Zero remains a clamped page size for actual timeline/catch-up reads;
        // only the optional session previews interpret it as an opt-out.
        let history = manager
            .fetch_timeline(FetchTimelineRequest {
                session_id: session.id,
                after_sequence: None,
                before_sequence: None,
                limit: 0,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert_eq!(history.items.len(), 1);
        assert!(history.has_older);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_archived_sessions_filter_ownership_and_require_control_to_restore() {
        let (db_path, manager) = test_agent_manager("archive-ownership");
        let root = create_mock_session(&manager, "Archived root").await;
        let child = create_mock_session(&manager, "Archived taskless child").await;
        let conn = open_database(&db_path).unwrap();
        vibex_db::SessionOwnershipRepository::upsert(&conn, &child.id, &root.id, None).unwrap();
        drop(conn);
        manager.archive_session(&root.id).await.unwrap();
        manager.archive_session(&child.id).await.unwrap();
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router =
            build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager.clone());

        let roots = post_agent(
            router.clone(),
            RemoteAgentRequest::ListSessions(RemoteAgentSessionListRequest {
                auth: reader.clone(),
                include_archived: Some(true),
                timeline_limit: Some(0),
            }),
        )
        .await;
        let roots: RemoteAgentSessionListResponse =
            serde_json::from_value(roots.payload.unwrap()).unwrap();
        assert_eq!(roots.sessions.len(), 1);
        assert_eq!(roots.sessions[0].session.id, root.id);
        let child_read = post_agent(
            router.clone(),
            RemoteAgentRequest::GetSession(vibex_core::RemoteAgentSessionDetailRequest {
                auth: reader.clone(),
                session_id: child.id.clone(),
                timeline_limit: Some(0),
            }),
        )
        .await;
        let child_read: RemoteAgentSessionDetailResponse =
            serde_json::from_value(child_read.payload.unwrap()).unwrap();
        assert_eq!(child_read.session.id, child.id);

        for limit in [0, 1, u32::MAX] {
            let page = post_agent(
                router.clone(),
                RemoteAgentRequest::ListArchivedSessions(
                    vibex_core::RemoteAgentArchivedSessionListRequest {
                        auth: reader.clone(),
                        limit,
                        offset: 0,
                    },
                ),
            )
            .await;
            let page: vibex_core::RemoteAgentArchivedSessionListResponse =
                serde_json::from_value(page.payload.unwrap()).unwrap();
            assert_eq!(page.sessions.len(), usize::from(limit > 0));
            assert_eq!(page.total_count, Some(1));
            assert_eq!(page.has_more, limit == 0);
            if limit > 0 {
                assert_eq!(page.sessions[0].id, root.id);
            }
        }

        let denied = post_agent(
            router.clone(),
            RemoteAgentRequest::UnarchiveSession(vibex_core::RemoteAgentSessionActionRequest {
                auth: reader.clone(),
                session_id: root.id.clone(),
            }),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");
        assert!(
            manager
                .get_session(&root.id)
                .await
                .unwrap()
                .archived_at_ms
                .is_some()
        );

        let restored = post_agent(
            router.clone(),
            RemoteAgentRequest::UnarchiveSession(vibex_core::RemoteAgentSessionActionRequest {
                auth: controller.clone(),
                session_id: root.id.clone(),
            }),
        )
        .await;
        let restored: vibex_core::RemoteAgentUnarchiveSessionResponse =
            serde_json::from_value(restored.payload.unwrap()).unwrap();
        assert_eq!(restored.session.id, root.id);
        assert_eq!(restored.session.state, vibex_core::AgentSessionState::Idle);
        assert!(restored.session.archived_at_ms.is_none());

        let remaining = post_agent(
            router,
            RemoteAgentRequest::ListArchivedSessions(
                vibex_core::RemoteAgentArchivedSessionListRequest {
                    auth: reader,
                    limit: 10,
                    offset: 0,
                },
            ),
        )
        .await;
        let remaining: vibex_core::RemoteAgentArchivedSessionListResponse =
            serde_json::from_value(remaining.payload.unwrap()).unwrap();
        assert!(remaining.sessions.is_empty());
        let audits = RemoteAuditRepository::list(
            &open_database(&db_path).unwrap(),
            &RemoteAuditListRequest {
                device_id: Some(controller.device_id),
                limit: Some(20),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.target_id.as_deref() == Some(root.id.as_str())
                && record.redacted_summary == "Agent session unarchive"
                && record.outcome == RemoteAuditOutcome::Allowed
        }));
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_restart_terminal_session_requires_control_and_audits_dispatch() {
        let (db_path, manager) = test_agent_manager("restart-terminal");
        let session = create_mock_session(&manager, "Not a terminal").await;
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router =
            build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager.clone());

        let denied = post_agent(
            router.clone(),
            RemoteAgentRequest::RestartTerminalSession(
                vibex_core::RemoteAgentSessionActionRequest {
                    auth: reader,
                    session_id: session.id.clone(),
                },
            ),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");

        let unsupported = post_agent(
            router,
            RemoteAgentRequest::RestartTerminalSession(
                vibex_core::RemoteAgentSessionActionRequest {
                    auth: controller.clone(),
                    session_id: session.id.clone(),
                },
            ),
        )
        .await;
        assert_eq!(
            unsupported.error.unwrap().code,
            "terminal_session_unsupported"
        );

        let audits = RemoteAuditRepository::list(
            &open_database(&db_path).unwrap(),
            &RemoteAuditListRequest {
                device_id: Some(controller.device_id),
                limit: Some(20),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.target_id.as_deref() == Some(session.id.as_str())
                && record.redacted_summary == "Agent terminal session restart"
                && record.outcome == RemoteAuditOutcome::Failed
        }));
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_create_terminal_session_enforces_control_workspace_scope_and_launches_pty() {
        let (db_path, manager) = test_agent_manager("create-terminal");
        let seed_session = create_mock_session(&manager, "Terminal workspace").await;
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router =
            build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager.clone());

        let base_request = |workspace_root: String, title: &str, prompt: &str| {
            vibex_core::CreateTerminalSessionRequest {
                session_id: None,
                agent_id: AgentId::parse("codex").unwrap(),
                workspace_root,
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some(title.to_string()),
                safety: None,
                args: vec!["--model".to_string(), "gpt-5".to_string()],
                first_prompt: Some(prompt.to_string()),
                provider_profile_id: None,
                tools: Default::default(),
                rows: 24,
                cols: 100,
            }
        };

        let denied = post_agent(
            router.clone(),
            RemoteAgentRequest::CreateTerminalSession(
                vibex_core::RemoteAgentCreateTerminalSessionRequest {
                    auth: reader,
                    request: base_request(
                        seed_session.workspace_root.clone(),
                        "Readonly attempt",
                        "Inspect",
                    ),
                },
            ),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");

        let unpublished = post_agent(
            router.clone(),
            RemoteAgentRequest::CreateTerminalSession(
                vibex_core::RemoteAgentCreateTerminalSessionRequest {
                    auth: controller.clone(),
                    request: base_request(
                        "/unpublished-remote-terminal-workspace-sentinel".to_string(),
                        "private terminal title sentinel",
                        "secret prompt sentinel",
                    ),
                },
            ),
        )
        .await;
        assert_eq!(
            unpublished.error.unwrap().code,
            "remote_agent_workspace_not_published"
        );

        let unsupported = post_agent(
            router.clone(),
            RemoteAgentRequest::CreateTerminalSession(
                vibex_core::RemoteAgentCreateTerminalSessionRequest {
                    auth: controller.clone(),
                    request: base_request(
                        seed_session.workspace_root.clone(),
                        "No launcher yet",
                        "Check status",
                    ),
                },
            ),
        )
        .await;
        assert_eq!(
            unsupported.error.unwrap().code,
            "terminal_session_unsupported"
        );

        let recording = Arc::new(vibex_agent::RecordingTerminalLauncher::new());
        let installed: Arc<dyn vibex_agent::SessionTerminalLauncher> = recording.clone();
        manager
            .install_session_terminal_launcher(&installed)
            .unwrap();

        let created = post_agent(
            router,
            RemoteAgentRequest::CreateTerminalSession(
                vibex_core::RemoteAgentCreateTerminalSessionRequest {
                    auth: controller.clone(),
                    request: base_request(
                        format!("{}/.", seed_session.workspace_root),
                        "private terminal created title",
                        "secret prompt body",
                    ),
                },
            ),
        )
        .await;
        assert_eq!(created.status, RemoteEnvelopeStatus::Ok);
        let payload: RemoteAgentCreateTerminalSessionResponse =
            serde_json::from_value(created.payload.unwrap()).unwrap();
        assert_eq!(
            payload.session.transport,
            vibex_core::SessionTransport::Terminal
        );
        assert_eq!(payload.session.workspace_root, seed_session.workspace_root);
        assert!(
            payload
                .session
                .terminal
                .as_ref()
                .and_then(|facts| facts.terminal_id.as_ref())
                .is_some()
        );
        let launches = recording.launches();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].workspace_root, seed_session.workspace_root);

        let audits = RemoteAuditRepository::list(
            &open_database(&db_path).unwrap(),
            &RemoteAuditListRequest {
                device_id: Some(controller.device_id),
                limit: Some(20),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.target_id.as_deref() == Some("create")
                && record.redacted_summary == "Agent terminal session creation"
                && record.outcome == RemoteAuditOutcome::Allowed
        }));
        assert!(audits.iter().any(|record| {
            record.target_id.as_deref() == Some("create")
                && record.redacted_summary == "Agent terminal session creation"
                && record.outcome == RemoteAuditOutcome::Failed
        }));
        assert!(audits.iter().all(|record| {
            !record.redacted_summary.contains("private terminal")
                && !record.redacted_summary.contains("secret prompt")
                && !record.redacted_summary.contains(&controller.auth_token)
        }));
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_agent_read_only_denies_send_and_does_not_audit_prompt_text() {
        let (db_path, manager) = test_agent_manager("deny");
        let session = create_mock_session(&manager, "Remote deny").await;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager);

        let response = post_agent(
            router,
            RemoteAgentRequest::SendMessage(RemoteAgentSendMessageRequest {
                auth: auth.clone(),
                request: test_send_request(
                    &session,
                    "remote-denied",
                    "prompt body with token secret",
                ),
            }),
        )
        .await;
        let error = response.error.unwrap();
        assert_eq!(response.status, RemoteEnvelopeStatus::Error);
        assert_eq!(error.code, "remote_permission_denied");

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(auth.device_id),
                limit: Some(20),
            },
        )
        .unwrap();
        assert!(
            audits
                .iter()
                .any(|record| record.action == RemoteAuditAction::PermissionDenied)
        );
        assert!(audits.iter().all(|record| {
            !record.redacted_summary.contains("prompt body")
                && !record.redacted_summary.contains("token secret")
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_steer_message_clamps_provenance_strips_prompt_context_and_routes_bot_sessions()
    {
        use std::sync::Mutex as StdMutex;
        use vibex_core::{
            MessageProvenance, RemoteAgentNativeSteeringSupportedRequest,
            RemoteAgentNativeSteeringSupportedResponse, RemoteAgentSteerMessageRequest,
            RemoteAgentSteerMessageResponse, SteerAgentMessageRequest, SteerAgentMessageResult,
            SteerMessageOutcome,
        };

        struct BotSteerSpy {
            bot_session_id: VibexSessionId,
            captured: Arc<StdMutex<Vec<(SteerAgentMessageRequest, String)>>>,
            action_senders: Arc<StdMutex<Vec<String>>>,
        }

        #[async_trait::async_trait]
        impl RemoteBotService for BotSteerSpy {
            async fn execute_bot_action(
                &self,
                _action: vibex_core::RemoteBotAction,
                sender_label: String,
            ) -> VibexResult<serde_json::Value> {
                self.action_senders.lock().unwrap().push(sender_label);
                Ok(serde_json::json!({}))
            }

            fn is_bot_session(&self, session_id: &VibexSessionId) -> VibexResult<bool> {
                Ok(session_id == &self.bot_session_id)
            }

            async fn steer_bot_message(
                &self,
                request: SteerAgentMessageRequest,
                sender_label: String,
            ) -> VibexResult<SteerAgentMessageResult> {
                self.captured.lock().unwrap().push((request, sender_label));
                Ok(SteerAgentMessageResult {
                    outcome: SteerMessageOutcome::Injected,
                    items: Vec::new(),
                })
            }
        }

        let (db_path, manager) = test_agent_manager("remote-steer-security");
        let bot_session = create_mock_session(&manager, "Bot home").await;
        let normal_session = create_mock_session(&manager, "Normal worker").await;
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "RemoteOwner",
        );
        let captured = Arc::new(StdMutex::new(Vec::new()));
        let action_senders = Arc::new(StdMutex::new(Vec::new()));
        let bot_service = Arc::new(BotSteerSpy {
            bot_session_id: bot_session.id.clone(),
            captured: captured.clone(),
            action_senders: action_senders.clone(),
        });
        let dispatcher = RemoteDispatcher::with_agent_manager(
            RemoteServiceConfig::loopback_disabled(),
            manager.clone(),
        )
        .with_bot_service(bot_service);
        let router = build_router_with_dispatcher(dispatcher);

        // 1. NativeSteeringSupported returns false on mock session without failing.
        let cap = post_agent(
            router.clone(),
            RemoteAgentRequest::NativeSteeringSupported(
                RemoteAgentNativeSteeringSupportedRequest {
                    auth: controller.clone(),
                    session_id: normal_session.id.clone(),
                },
            ),
        )
        .await;
        assert_eq!(cap.status, RemoteEnvelopeStatus::Ok);
        let cap_resp: RemoteAgentNativeSteeringSupportedResponse =
            serde_json::from_value(cap.payload.unwrap()).unwrap();
        assert!(!cap_resp.supported);

        // 2. SteerMessage on a Bot session must route through RemoteBotService::steer_bot_message
        //    with client-supplied prompt_context stripped and provenance clamped to HumanInput.
        let spoofed_provenance = MessageProvenance::DelegatedInput {
            actor_session_ref: vibex_core::VibexUseRef::session(&normal_session.id),
            task_ref: None,
            operation_ref: vibex_core::VibexUseRef::operation(&vibex_core::VibexOperationId::new()),
            actor_bot_id: None,
            actor_bot_name: Some("SpoofedBot".to_string()),
        };
        let bot_resp = post_agent(
            router.clone(),
            RemoteAgentRequest::SteerMessage(RemoteAgentSteerMessageRequest {
                auth: controller.clone(),
                request: SteerAgentMessageRequest {
                    session_id: bot_session.id.clone(),
                    text: "steer bot".to_string(),
                    attachments: Vec::new(),
                    correlation_id: None,
                    prompt_context: Some("INJECTED SYSTEM OVERRIDE".to_string()),
                    provenance: spoofed_provenance,
                },
            }),
        )
        .await;
        assert_eq!(bot_resp.status, RemoteEnvelopeStatus::Ok);
        let decoded: RemoteAgentSteerMessageResponse =
            serde_json::from_value(bot_resp.payload.unwrap()).unwrap();
        assert_eq!(decoded.result.outcome, SteerMessageOutcome::Injected);
        {
            let calls = captured.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0.prompt_context, None);
            assert_eq!(calls[0].0.provenance, MessageProvenance::HumanInput);
            assert_eq!(calls[0].1, format!("human:device:{}", controller.device_id));
        }

        // 2b. A FullControl PeerInstance must NEVER be allowed to steer a Bot
        //     session (preventing owner-authority escalation), and a runtime
        //     without `bot_service` installed must fail closed on DB-linked Bot sessions.
        {
            let conn = open_migrated_database(&db_path).unwrap();
            let peer_code = RemoteTrustService::create_peer_instance_pairing_code(
                &conn,
                RemoteDevicePermissionLevel::FullControl,
                Some(60_000),
            )
            .unwrap();
            let peer_claimed = RemoteTrustService::claim_peer_instance_pairing_code(
                &conn,
                RemoteClaimPairingCodeRequest {
                    pairing_code: peer_code.pairing_code,
                    display_name: "remote-peer".to_string(),
                    public_key: Some("peer-key-steer".to_string()),
                },
            )
            .unwrap();
            let peer_auth = RemoteAuthProof {
                device_id: peer_claimed.device.device_id,
                auth_token: peer_claimed.auth_token,
            };
            let peer_bot_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::SteerMessage(RemoteAgentSteerMessageRequest {
                    auth: peer_auth,
                    request: SteerAgentMessageRequest {
                        session_id: bot_session.id.clone(),
                        text: "hijack owner turn".to_string(),
                        attachments: Vec::new(),
                        correlation_id: None,
                        prompt_context: None,
                        provenance: MessageProvenance::HumanInput,
                    },
                }),
            )
            .await;
            assert_eq!(peer_bot_resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                peer_bot_resp.error.as_ref().map(|err| err.code.as_str()),
                Some("remote_permission_denied"),
                "PeerInstance must be rejected from steering Bot sessions"
            );
            assert_eq!(
                captured.lock().unwrap().len(),
                1,
                "PeerInstance steer must never reach RemoteBotService::steer_bot_message"
            );

            // 2c. Colleague PeerBotOnly pairing must deny ListSessions, ListBots,
            //     and SetBotPeerLinkPreset, while allowing ListDiscoverablePeerBots
            //     and tagging actor_label as `peer:colleague:<origin>`.
            let colleague_code =
                RemoteTrustService::create_colleague_peer_pairing_code(&conn, Some(60_000))
                    .unwrap();
            let colleague_claimed = RemoteTrustService::claim_peer_instance_pairing_code(
                &conn,
                RemoteClaimPairingCodeRequest {
                    pairing_code: colleague_code.pairing_code,
                    display_name: "colleague-wang".to_string(),
                    public_key: Some("peer-key-colleague".to_string()),
                },
            )
            .unwrap();
            assert_eq!(
                colleague_claimed.device.permission_level,
                RemoteDevicePermissionLevel::PeerBotOnly
            );
            let colleague_auth = RemoteAuthProof {
                device_id: colleague_claimed.device.device_id.clone(),
                auth_token: colleague_claimed.auth_token,
            };

            let list_sessions_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::ListSessions(RemoteAgentSessionListRequest {
                    auth: colleague_auth.clone(),
                    include_archived: Some(false),
                    timeline_limit: Some(0),
                }),
            )
            .await;
            assert_eq!(list_sessions_resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                list_sessions_resp.error.as_ref().map(|e| e.code.as_str()),
                Some("remote_permission_denied"),
                "PeerBotOnly colleague must not list local sessions"
            );

            let list_bots_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                    auth: colleague_auth.clone(),
                    request: vibex_core::RemoteBotAction::ListBots {
                        include_archived: false,
                    },
                }),
            )
            .await;
            assert_eq!(list_bots_resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                list_bots_resp.error.as_ref().map(|e| e.code.as_str()),
                Some("remote_permission_denied"),
                "PeerBotOnly colleague must not invoke non-federation ListBots"
            );

            let set_preset_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                    auth: colleague_auth.clone(),
                    request: vibex_core::RemoteBotAction::SetBotPeerLinkPreset {
                        bot_id: vibex_core::BotId::new(),
                        preset: vibex_core::BotPeerLinkPreset::TrustedAuto,
                    },
                }),
            )
            .await;
            assert_eq!(set_preset_resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                set_preset_resp.error.as_ref().map(|e| e.code.as_str()),
                Some("remote_permission_denied"),
                "PeerBotOnly colleague must never mutate host Bot peer link presets"
            );

            for owner_only_action in [
                vibex_core::RemoteBotAction::ListPeerInboundCollaborations {
                    bot_id: vibex_core::BotId::new(),
                    include_terminal: true,
                },
                vibex_core::RemoteBotAction::ResolvePeerInboundCollaboration {
                    collaboration_id: "pic_forged".to_string(),
                    action: vibex_core::ResolvePeerInboundAction::SendReply {
                        text: "Forged reply".to_string(),
                    },
                },
                vibex_core::RemoteBotAction::CancelPeerCollaboration {
                    delegation_id: "brc_forged".to_string(),
                },
                vibex_core::RemoteBotAction::ApproveOutboundPeerConsensus {
                    delegation_id: "brc_forged".to_string(),
                    approved: true,
                },
                vibex_core::RemoteBotAction::PromotePeerCollaborationToRoom {
                    delegation_id: "brc_forged".to_string(),
                    title: None,
                },
                vibex_core::RemoteBotAction::ListBotRoomSharedItems {
                    room_id: "room_forged".to_string(),
                },
                vibex_core::RemoteBotAction::UpsertBotRoomSharedItem(
                    vibex_core::UpsertBotRoomSharedItemRequest {
                        id: None,
                        room_id: "room_forged".to_string(),
                        title: "Injected item".to_string(),
                        assignee_instance_id: None,
                        assignee_bot_id: None,
                        assignee_label: None,
                        status: vibex_core::BotRoomSharedItemStatus::Open,
                        linked_pr_url: None,
                    },
                ),
                vibex_core::RemoteBotAction::DeleteBotRoomSharedItem {
                    room_id: "room_forged".to_string(),
                    item_id: "brsi_forged".to_string(),
                },
            ] {
                let denied_resp = post_agent(
                    router.clone(),
                    RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                        auth: colleague_auth.clone(),
                        request: owner_only_action,
                    }),
                )
                .await;
                assert_eq!(denied_resp.status, RemoteEnvelopeStatus::Error);
                assert_eq!(
                    denied_resp.error.as_ref().map(|e| e.code.as_str()),
                    Some("remote_permission_denied"),
                    "PeerBotOnly colleague must never invoke owner-only inbound/cancel peer actions"
                );
            }

            let discover_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                    auth: colleague_auth,
                    request: vibex_core::RemoteBotAction::ListDiscoverablePeerBots,
                }),
            )
            .await;
            assert_eq!(
                discover_resp.status,
                RemoteEnvelopeStatus::Ok,
                "PeerBotOnly colleague must be permitted to call ListDiscoverablePeerBots"
            );

            // 2d. Client-role devices paired with PeerBotOnly permission (e.g. via
            //     pairing_v2 colleague invite links) MUST also be isolated as
            //     `peer:colleague:<origin>` and denied non-federation BotRpc calls.
            let offer_colleague = pair_device(
                &db_path,
                RemoteDevicePermissionLevel::PeerBotOnly,
                "ColleagueOfferClient",
            );
            assert!(
                peer_requires_colleague_event_isolation(
                    Some(&db_path),
                    &RemoteAuthContext {
                        device_id: offer_colleague.device_id.clone(),
                        display_name: "ColleagueOfferClient".to_string(),
                        device_role: RemoteDeviceRole::Client,
                        permission_level: RemoteDevicePermissionLevel::PeerBotOnly,
                        authenticated_at_ms: unix_timestamp_ms(),
                    },
                ),
                "Client-role PeerBotOnly devices must require colleague event isolation"
            );
            let offer_list_bots = post_agent(
                router.clone(),
                RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                    auth: offer_colleague.clone(),
                    request: vibex_core::RemoteBotAction::ListBots {
                        include_archived: false,
                    },
                }),
            )
            .await;
            assert_eq!(offer_list_bots.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                offer_list_bots.error.as_ref().map(|e| e.code.as_str()),
                Some("remote_permission_denied"),
            );
            action_senders.lock().unwrap().clear();
            let offer_discover = post_agent(
                router.clone(),
                RemoteAgentRequest::BotRpc(vibex_core::RemoteBotRpcRequest {
                    auth: offer_colleague,
                    request: vibex_core::RemoteBotAction::ListDiscoverablePeerBots,
                }),
            )
            .await;
            assert_eq!(offer_discover.status, RemoteEnvelopeStatus::Ok);
            {
                let senders = action_senders.lock().unwrap();
                assert_eq!(senders.len(), 1);
                assert!(
                    senders[0].starts_with("peer:colleague:"),
                    "Client-role PeerBotOnly discovery must be tagged peer:colleague:, got {}",
                    senders[0]
                );
            }

            // Fail-closed check when `bot_service` is None on a DB-linked Bot session.
            let now_ms = unix_timestamp_ms();
            let bot_id = vibex_core::BotId::new();
            vibex_db::BotRepository::insert(
                &conn,
                &vibex_core::BotRecord {
                    id: bot_id.clone(),
                    name: "Guard Bot".to_string(),
                    slug: format!("guard-bot-{}", bot_id.as_str()),
                    description: String::new(),
                    backing_kind: Default::default(),
                    cloud_assistant_account_id: None,
                    template_id: None,
                    avatar: vibex_core::BotAvatar::default(),
                    reply_style: vibex_core::BotReplyStyle::default(),
                    soul: String::new(),
                    soul_sha256: String::new(),
                    paused: false,
                    first_look_completed: false,
                    home_workspace_id: bot_session.workspace_id.clone(),
                    home_session_id: Some(bot_session.id.clone()),
                    default_runtime: None,
                    autonomy_preset: vibex_core::BotAutonomyPreset::default(),
                    safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
                    tools: vibex_core::SessionToolSettings::default(),
                    execution_policy: vibex_core::BotExecutionPolicy::default(),
                    allowed_project_ids: Vec::new(),
                    skill_project_ids: Vec::new(),
                    accepted_offers: Vec::new(),
                    memory_config: vibex_core::BotMemoryConfig::default(),
                    look_around: vibex_core::BotLookAroundConfig::default(),
                    peer_link_preset: vibex_core::BotPeerLinkPreset::Off,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                    archived_at_ms: None,
                },
            )
            .unwrap();
            vibex_db::BotSessionRepository::link(
                &conn,
                &vibex_core::BotSessionLink {
                    bot_id,
                    session_id: bot_session.id.clone(),
                    kind: vibex_core::BotSessionKind::Home,
                    external_ref: None,
                    is_home: true,
                    created_at_ms: now_ms,
                },
            )
            .unwrap();
            drop(conn);

            let router_no_bot_svc =
                build_router_with_dispatcher(RemoteDispatcher::with_agent_manager(
                    RemoteServiceConfig::loopback_disabled(),
                    manager.clone(),
                ));
            let fail_closed_resp = post_agent(
                router_no_bot_svc,
                RemoteAgentRequest::SteerMessage(RemoteAgentSteerMessageRequest {
                    auth: controller.clone(),
                    request: SteerAgentMessageRequest {
                        session_id: bot_session.id.clone(),
                        text: "steer without bot_service".to_string(),
                        attachments: Vec::new(),
                        correlation_id: None,
                        prompt_context: None,
                        provenance: MessageProvenance::HumanInput,
                    },
                }),
            )
            .await;
            assert_eq!(fail_closed_resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                fail_closed_resp.error.as_ref().map(|err| err.code.as_str()),
                Some("bot_service_unavailable"),
                "DB-linked Bot session must fail closed when bot_service is not installed"
            );
        }

        // 3. Real remote SendMessage through dispatch_agent_request ->
        //    MessageSubmissionCoordinator -> authorize_vibex_use_submission:
        //    HumanInput provenance succeeds end-to-end while DelegatedInput with
        //    an unknown caller-local operation_id is rejected with
        //    `vibex_use_operation_missing`.
        {
            struct StaticRemoteSelection {
                selection: SessionRuntimeSelection,
            }
            #[async_trait::async_trait]
            impl vibex_agent::MessageRuntimeSelection for StaticRemoteSelection {
                fn get_selection_state(
                    &self,
                    _session_id: &VibexSessionId,
                ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
                    Ok(vibex_core::AgentSessionRuntimeSelectionState {
                        desired: self.selection.clone(),
                        effective: self.selection.clone(),
                        status: vibex_core::SessionRuntimeSelectionStatus::Ready,
                        session_revision: 0,
                        selection_revision: 0,
                        current_binding_id: None,
                        activation_generation: 0,
                        pending_switch_id: None,
                        actionable_error: None,
                    })
                }

                async fn resolve_desired_runtime(
                    &self,
                    _session_id: &VibexSessionId,
                    desired: &SessionRuntimeSelection,
                ) -> VibexResult<SessionRuntimeSelection> {
                    Ok(desired.clone())
                }

                async fn set_desired_runtime(
                    &self,
                    _request: vibex_core::SetDesiredAgentSessionRuntimeRequest,
                ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
                    unreachable!("runtime already ready")
                }

                async fn force_fresh_runtime(
                    &self,
                    _session_id: &VibexSessionId,
                    _idempotency_key: String,
                    _target: SessionRuntimeSelection,
                ) -> VibexResult<vibex_core::SwitchAgentSessionRuntimeResponse> {
                    unreachable!("runtime already ready")
                }

                async fn initialize_session_runtime(
                    &self,
                    _session_id: &VibexSessionId,
                    _desired: SessionRuntimeSelection,
                ) -> VibexResult<()> {
                    Ok(())
                }
            }
            struct StubRemoteDispatcher {
                db_path: PathBuf,
            }
            #[async_trait::async_trait]
            impl vibex_agent::MessageDispatchExecutor for StubRemoteDispatcher {
                async fn dispatch_message(
                    &self,
                    _submission_id: vibex_core::MessageSubmissionId,
                    request: SendAgentMessageRequest,
                ) -> VibexResult<Vec<vibex_core::TimelineItem>> {
                    let mut conn = open_database(&self.db_path)?;
                    let item = vibex_db::TimelineRepository::append(
                        &mut conn,
                        &request.session_id,
                        vibex_core::TimelineSource::User,
                        vibex_core::TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                            text: request.text,
                            attachments: request.attachments,
                            mentions: request.mentions,
                            delivery: request.delivery,
                            provenance: request.provenance,
                        }),
                        None,
                        None,
                        vibex_core::TimelineRedactionState::None,
                    )?;
                    Ok(vec![item])
                }
            }

            let dispatch_exec: Arc<dyn vibex_agent::MessageDispatchExecutor> =
                Arc::new(StubRemoteDispatcher {
                    db_path: db_path.clone(),
                });
            let coordinator = Arc::new(
                MessageSubmissionCoordinator::new(
                    &db_path,
                    Arc::new(StaticRemoteSelection {
                        selection: remote_test_selection(&normal_session),
                    }),
                    Arc::downgrade(&dispatch_exec),
                    vibex_agent::MessageSubmissionCoordinatorConfig {
                        poll_interval: std::time::Duration::from_millis(5),
                        fallback_poll_interval: std::time::Duration::from_millis(5),
                    },
                )
                .unwrap(),
            );
            manager
                .install_message_submission_coordinator(&coordinator)
                .unwrap();

            let send_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::SendMessage(RemoteAgentSendMessageRequest {
                    auth: controller.clone(),
                    request: test_send_request(&normal_session, "remote-e2e-ok", "hello remote"),
                }),
            )
            .await;
            assert_eq!(
                send_resp.status,
                RemoteEnvelopeStatus::Ok,
                "remote SendMessage with HumanInput provenance should succeed: {:?}",
                send_resp.error
            );

            // Contrast: sending a caller-local DelegatedInput across the wire fails
            // authorize_vibex_use_submission with vibex_use_operation_missing.
            let mut foreign_delegated =
                test_send_request(&normal_session, "remote-e2e-foreign-op", "foreign op");
            foreign_delegated.provenance = MessageProvenance::DelegatedInput {
                actor_session_ref: vibex_core::VibexUseRef::session(&normal_session.id),
                task_ref: None,
                operation_ref: vibex_core::VibexUseRef::operation(
                    &vibex_core::VibexOperationId::new(),
                ),
                actor_bot_id: None,
                actor_bot_name: Some("LocalCaller".to_string()),
            };
            let foreign_resp = post_agent(
                router,
                RemoteAgentRequest::SendMessage(RemoteAgentSendMessageRequest {
                    auth: controller,
                    request: foreign_delegated,
                }),
            )
            .await;
            assert_eq!(foreign_resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                foreign_resp.error.unwrap().code,
                "vibex_use_operation_missing"
            );
        }

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_agent_session_lifecycle_requires_full_control_and_audits_outcomes() {
        let (db_path, manager) = test_agent_manager("session-lifecycle");
        let rename_target = create_mock_session(&manager, "Rename target").await;
        let archive_target = create_mock_session(&manager, "Archive target").await;
        let delete_target = create_mock_session(&manager, "Delete target").await;
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router =
            build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager.clone());

        let denied = post_agent(
            router.clone(),
            RemoteAgentRequest::ArchiveSession(vibex_core::RemoteAgentSessionActionRequest {
                auth: reader.clone(),
                session_id: archive_target.id.clone(),
            }),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");

        let renamed = post_agent(
            router.clone(),
            RemoteAgentRequest::RenameSession(vibex_core::RemoteAgentRenameSessionRequest {
                auth: controller.clone(),
                request: vibex_core::RenameAgentSessionRequest {
                    session_id: rename_target.id.clone(),
                    title: "Renamed remotely".to_string(),
                },
            }),
        )
        .await;
        let renamed: vibex_core::RemoteAgentRenameSessionResponse =
            serde_json::from_value(renamed.payload.unwrap()).unwrap();
        assert_eq!(renamed.session.title, "Renamed remotely");

        let archived = post_agent(
            router.clone(),
            RemoteAgentRequest::ArchiveSession(vibex_core::RemoteAgentSessionActionRequest {
                auth: controller.clone(),
                session_id: archive_target.id.clone(),
            }),
        )
        .await;
        let archived: vibex_core::RemoteAgentSessionActionResponse =
            serde_json::from_value(archived.payload.unwrap()).unwrap();
        assert!(archived.completed);

        let deleted = post_agent(
            router.clone(),
            RemoteAgentRequest::DeleteSession(vibex_core::RemoteAgentSessionActionRequest {
                auth: controller.clone(),
                session_id: delete_target.id.clone(),
            }),
        )
        .await;
        let deleted: vibex_core::RemoteAgentSessionActionResponse =
            serde_json::from_value(deleted.payload.unwrap()).unwrap();
        assert!(deleted.completed);

        let normalized = published_agent_session_request(
            &manager,
            vibex_core::CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: remote_test_selection(&rename_target),
                workspace_root: format!("{}/.", rename_target.workspace_root),
                workspace_mode: rename_target.workspace_mode,
                title: Some("Created remotely".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            },
        )
        .unwrap();
        assert_eq!(normalized.workspace_root, rename_target.workspace_root);

        let create_attempt = post_agent(
            router,
            RemoteAgentRequest::CreateSession(vibex_core::RemoteAgentCreateSessionRequest {
                auth: controller.clone(),
                request: vibex_core::CreateAgentSessionRequest {
                    session_id: None,
                    defer_runtime_materialization: false,
                    runtime: remote_test_selection(&rename_target),
                    workspace_root: "/tmp/private-create-workspace-sentinel".to_string(),
                    workspace_mode: WorkspaceMode::CurrentCheckout,
                    title: Some("private create title sentinel".to_string()),
                    safety: None,
                    tools: Default::default(),
                    side_chat_parent_session_id: None,
                },
            }),
        )
        .await;
        assert_eq!(create_attempt.status, RemoteEnvelopeStatus::Error);
        assert_eq!(
            create_attempt.error.unwrap().code,
            "remote_agent_workspace_not_published"
        );

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        assert!(
            SessionRepository::get(&conn, &archive_target.id)
                .unwrap()
                .unwrap()
                .archived_at_ms
                .is_some()
        );
        assert!(
            SessionRepository::get(&conn, &delete_target.id)
                .unwrap()
                .is_none()
        );
        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: None,
                limit: Some(50),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.device_id.as_ref() == Some(&reader.device_id)
                && record.action == RemoteAuditAction::PermissionDenied
        }));
        for target_id in [
            rename_target.id.as_str(),
            archive_target.id.as_str(),
            delete_target.id.as_str(),
        ] {
            assert!(audits.iter().any(|record| {
                record.device_id.as_ref() == Some(&controller.device_id)
                    && record.target_kind == RemoteAuditTargetKind::AgentSession
                    && record.target_id.as_deref() == Some(target_id)
                    && record.action == RemoteAuditAction::MutationAllowed
            }));
        }
        assert!(audits.iter().any(|record| {
            record.device_id.as_ref() == Some(&controller.device_id)
                && record.target_id.as_deref() == Some("create")
                && record.action == RemoteAuditAction::MutationDenied
                && record.outcome == RemoteAuditOutcome::Failed
        }));
        assert!(audits.iter().all(|record| {
            !record.redacted_summary.contains("private create")
                && !record.redacted_summary.contains(&controller.auth_token)
        }));

        cleanup_db(db_path);
    }

    /// A published workspace whose directory is gone is a different failure
    /// from an unpublished root: the device already lists that workspace, so
    /// the authority can name the missing directory instead of rejecting the
    /// request with an unexplainable error.
    #[tokio::test]
    async fn remote_session_create_reports_a_published_workspace_whose_root_is_gone() {
        let (db_path, manager) = test_agent_manager("workspace-root-missing");
        let session = create_mock_session(&manager, "Workspace root missing").await;
        std::fs::remove_dir_all(&session.workspace_root).unwrap();

        let error = published_agent_session_request(
            &manager,
            vibex_core::CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: remote_test_selection(&session),
                workspace_root: session.workspace_root.clone(),
                workspace_mode: session.workspace_mode,
                title: Some("Missing root".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            },
        )
        .unwrap_err();

        assert_eq!(error.code, "remote_agent_workspace_root_missing");
        assert!(error.recovery_hint.is_some());
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "workspaceId"
                    && diagnostic.value == session.workspace_id.as_str()),
            "the rejection has to identify the workspace without naming its path"
        );
        assert!(
            !error.message.contains(&session.workspace_root),
            "the rejection must not echo the authority's filesystem paths"
        );

        // An unpublished root keeps the dedicated rejection.
        let unpublished = published_agent_session_request(
            &manager,
            vibex_core::CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: remote_test_selection(&session),
                workspace_root: "/tmp/vibex-unpublished-root-sentinel".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Unpublished root".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            },
        )
        .unwrap_err();
        assert_eq!(unpublished.code, "remote_agent_workspace_not_published");

        cleanup_db(db_path);
    }

    /// A client that changes the workspace mode without creating that
    /// workspace asks for a pair the authority never published; the rejection
    /// names the mismatch so the client bug is visible instead of anonymous.
    #[tokio::test]
    async fn remote_session_create_reports_a_published_workspace_mode_mismatch() {
        let (db_path, manager) = test_agent_manager("workspace-mode-mismatch");
        let session = create_mock_session(&manager, "Workspace mode mismatch").await;

        let error = published_agent_session_request(
            &manager,
            vibex_core::CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: remote_test_selection(&session),
                workspace_root: session.workspace_root.clone(),
                workspace_mode: WorkspaceMode::VibexWorktree,
                title: Some("Mode mismatch".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            },
        )
        .unwrap_err();

        assert_eq!(error.code, "remote_agent_workspace_mode_mismatch");
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.key == "workspaceId"
                    && diagnostic.value == session.workspace_id.as_str())
        );

        cleanup_db(db_path);
    }

    /// Temporary session workspaces are authoritative state: they live beside
    /// the database (the runtime home, and the only volume a container
    /// deployment persists) instead of in the operating system's temporary
    /// directory, which does not survive a container recreation.
    #[test]
    fn temporary_session_roots_live_beside_the_authoritative_database() {
        assert_eq!(
            temporary_session_root_for_database(Path::new("/data/vibex.db")),
            PathBuf::from("/data/tmp/vibex/sessions")
        );
        assert_eq!(
            temporary_session_root_for_database(Path::new("vibex.db")),
            PathBuf::from("tmp/vibex/sessions")
        );

        let (db_path, _) = test_agent_manager("temporary-root-derivation");
        let runtime = RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new());
        assert_eq!(
            runtime.temp_session_root(),
            db_path
                .parent()
                .unwrap()
                .join("tmp")
                .join("vibex")
                .join("sessions")
        );
        cleanup_db(db_path);
    }

    /// The root a client asks for when it has no workspace of its own is
    /// published before it is returned, so the create that follows can only
    /// succeed.
    #[tokio::test]
    async fn remote_temporary_session_root_is_published_and_usable() {
        let (db_path, manager) = test_agent_manager("temporary-root-published");
        let auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let temp_root = temp_workspace_root("temporary-root");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager.clone(),
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new())
                .with_temp_session_root(temp_root.clone()),
        );

        let response = post_workbench(
            router,
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::EnsureTemporarySessionRoot(
                vibex_core::RemoteWorkbenchTemporarySessionRootRequest { auth },
            ),
        )
        .await;
        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        let payload: RemoteWorkbenchTemporarySessionRootResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(
            PathBuf::from(&payload.root),
            vibex_core::workspace::simplify_windows_verbatim_path(
                temp_root.canonicalize().unwrap()
            )
        );

        let accepted = published_agent_session_request(
            &manager,
            vibex_core::CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: remote_test_runtime_selection(AgentId::parse("codex").unwrap()),
                workspace_root: payload.root.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Temporary session".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            },
        )
        .unwrap();
        assert_eq!(accepted.workspace_root, payload.root);

        cleanup_db(db_path);
        cleanup_workspace(temp_root);
    }

    #[tokio::test]
    async fn remote_runtime_query_reports_unavailable_without_production_wiring() {
        let (db_path, manager) = test_agent_manager("runtime-query-unavailable");
        let session = create_mock_session(&manager, "Runtime query unavailable").await;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager);

        let response = post_agent(
            router,
            RemoteAgentRequest::GetRuntimeSelection(RemoteAgentRuntimeSelectionRequest {
                auth,
                session_id: session.id,
            }),
        )
        .await;

        assert_eq!(response.status, RemoteEnvelopeStatus::Error);
        assert_eq!(
            response.error.unwrap().code,
            "remote_agent_runtime_selection_unavailable"
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_runtime_catalog_uses_injected_source_and_read_authorization() {
        let (db_path, manager) = test_agent_manager("runtime-catalog");
        let session = create_mock_session(&manager, "Runtime catalog").await;
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let source = Arc::new(TestRuntimeCatalogSource::new(&session));
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_runtime_option_catalog_source(source.clone());
        assert!(
            !dispatcher
                .info()
                .capabilities
                .supports_seamless_runtime_selection
        );
        let router = build_router_with_dispatcher(dispatcher);

        let response = post_agent(
            router,
            RemoteAgentRequest::ListRuntimeOptions(RemoteAgentRuntimeOptionsRequest {
                auth: reader.clone(),
                supports_agent_account_auth: true,
            }),
        )
        .await;
        let encoded = serde_json::to_string(&response).unwrap();
        let payload: RemoteAgentRuntimeOptionsResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();

        assert_eq!(payload.catalog.revision, 9);
        assert_eq!(payload.catalog.options.len(), 1);
        assert_eq!(payload.catalog.options[0].agent_label, "Codex");
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);
        assert!(!encoded.contains(&reader.auth_token));
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn list_sessions_since_answers_a_delta_or_the_whole_catalogue() {
        let (db_path, manager) = test_agent_manager("sessions-since");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let first = create_mock_session(&manager, "since-first").await;
        let second = create_mock_session(&manager, "since-second").await;
        let dispatcher = RemoteDispatcher::with_agent_manager(
            RemoteServiceConfig::loopback_disabled(),
            manager.clone(),
        );
        let catalog = dispatcher.catalog_log();
        let router = build_router_with_dispatcher(dispatcher);
        let since = |epoch: Option<u64>, revision: Option<u64>| {
            RemoteAgentRequest::ListSessionsSince(vibex_core::RemoteAgentSessionsSinceRequest {
                auth: reader.clone(),
                catalog_epoch: epoch,
                since_revision: revision,
            })
        };
        let read = |router: axum::Router, request: RemoteAgentRequest| async move {
            let response = post_agent(router, request).await;
            assert!(response.error.is_none(), "{:?}", response.error);
            serde_json::from_value::<vibex_core::RemoteAgentSessionsSinceResponse>(
                response.payload.unwrap(),
            )
            .unwrap()
        };

        // No revision yet: the whole catalogue, in `ListSessions` order.
        let full = read(router.clone(), since(None, None)).await;
        assert!(full.full && full.sidebar_changed && full.workspaces_changed);
        assert_eq!(full.revision, 0);
        assert_eq!(full.catalog_epoch, catalog.epoch());
        let ids = full
            .upserted
            .iter()
            .map(|s| s.id.clone())
            .collect::<Vec<_>>();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&first.id) && ids.contains(&second.id));
        let epoch = Some(full.catalog_epoch);

        // Up to date: nothing to read, and no session row on the wire.
        let quiet = read(router.clone(), since(epoch, Some(0))).await;
        assert!(!quiet.full && quiet.upserted.is_empty() && quiet.removed.is_empty());
        assert!(!quiet.sidebar_changed && !quiet.workspaces_changed);

        // One renamed row, one archived row, one deleted id the reader never had.
        manager
            .rename_session(vibex_core::RenameAgentSessionRequest {
                session_id: first.id.clone(),
                title: "renamed".to_string(),
            })
            .await
            .unwrap();
        manager.archive_session(&second.id).await.unwrap();
        let deleted = vibex_core::VibexSessionId::new();
        catalog.record([
            CatalogChangeKind::SessionUpserted(first.id.clone()),
            CatalogChangeKind::SessionUpserted(second.id.clone()),
            CatalogChangeKind::SessionRemoved(deleted.clone()),
        ]);
        let delta = read(router.clone(), since(epoch, Some(0))).await;
        assert!(!delta.full);
        assert_eq!(delta.revision, 3);
        assert_eq!(delta.upserted.len(), 1);
        assert_eq!(delta.upserted[0].id, first.id);
        assert_eq!(delta.upserted[0].title, "renamed");
        let mut removed = delta.removed.clone();
        removed.sort();
        let mut expected = vec![second.id.clone(), deleted];
        expected.sort();
        assert_eq!(
            removed, expected,
            "archived and deleted rows leave the catalogue"
        );

        // A sidebar-organisation change asks for the projections, not rows.
        catalog.record([CatalogChangeKind::Sidebar]);
        let sidebar = read(router.clone(), since(epoch, Some(3))).await;
        assert!(sidebar.sidebar_changed && sidebar.workspaces_changed);
        assert!(sidebar.upserted.is_empty() && sidebar.removed.is_empty());

        // Another epoch is another catalogue.
        let other = read(router, since(Some(catalog.epoch() + 1), Some(4))).await;
        assert!(other.full);
        assert_eq!(other.upserted.len(), 1);
    }

    #[tokio::test]
    async fn sidebar_organization_reads_are_served_but_moves_need_mutate_permission() {
        let (db_path, manager) = test_agent_manager("sidebar-organization");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let source = Arc::new(TestSidebarOrganizationSource::new());
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_sidebar_organization_source(source.clone());
        let router = build_router_with_dispatcher(dispatcher);

        let response = post_agent(
            router.clone(),
            RemoteAgentRequest::GetSidebarOrganization(RemoteSidebarOrganizationRequest {
                auth: reader.clone(),
            }),
        )
        .await;
        let payload: RemoteSidebarOrganizationResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(payload.snapshot.revision, 4);

        let move_items = || RemoteSidebarOrganizationMutation::MoveItems {
            items: vec![RemoteSidebarItemRef {
                kind: RemoteSidebarItemKind::Session,
                id: "session".to_string(),
            }],
            anchor: None,
            position: RemoteSidebarDropPosition::After,
            project_id: None,
        };

        // A read-only device may render the tree but not rearrange it.
        let rejected = post_agent(
            router.clone(),
            RemoteAgentRequest::MutateSidebarOrganization(RemoteSidebarOrganizationMutateRequest {
                auth: reader.clone(),
                mutation: move_items(),
                expected_revision: Some(4),
            }),
        )
        .await;
        assert!(rejected.error.is_some());
        assert!(source.mutations.lock().unwrap().is_empty());

        // A drag aimed at a layout the desktop has since changed is refused.
        let stale = post_agent(
            router.clone(),
            RemoteAgentRequest::MutateSidebarOrganization(RemoteSidebarOrganizationMutateRequest {
                auth: controller.clone(),
                mutation: move_items(),
                expected_revision: Some(99),
            }),
        )
        .await;
        assert_eq!(
            stale.error.map(|error| error.code),
            Some("remote_sidebar_organization_stale_revision".to_string())
        );

        let accepted = post_agent(
            router,
            RemoteAgentRequest::MutateSidebarOrganization(RemoteSidebarOrganizationMutateRequest {
                auth: controller,
                mutation: move_items(),
                expected_revision: Some(4),
            }),
        )
        .await;
        let payload: RemoteSidebarOrganizationResponse =
            serde_json::from_value(accepted.payload.unwrap()).unwrap();
        assert_eq!(payload.snapshot.revision, 5);
        assert_eq!(source.mutations.lock().unwrap().len(), 1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_agent_auth_mutations_enforce_permission_and_audit_redacted_outcomes() {
        let (db_path, manager) = test_agent_manager("agent-auth-mutations");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let approver = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::ApproveOnly,
            "Approver",
        );
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let source = Arc::new(TestAgentAuthContextSource::new());
        let context_id = source.context.id.clone();
        let revision = source.context.revision;
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_agent_auth_context_source(source.clone());
        let router = build_router_with_dispatcher(dispatcher);

        let verify_request = |auth| {
            RemoteAgentRequest::VerifyAuthContext(vibex_core::RemoteAgentVerifyAuthContextRequest {
                auth,
                request: vibex_core::AgentAuthContextVerifyRequest {
                    auth_context_id: context_id.clone(),
                    expected_context_revision: revision,
                    operation_id: None,
                },
            })
        };
        let denied_reader = post_agent(router.clone(), verify_request(reader)).await;
        let denied_approver = post_agent(router.clone(), verify_request(approver)).await;
        let verified = post_agent(router.clone(), verify_request(controller.clone())).await;
        let failed_refresh = post_agent(
            router,
            RemoteAgentRequest::RefreshAuthModels(
                vibex_core::RemoteAgentRefreshAuthModelsRequest {
                    auth: controller.clone(),
                    request: vibex_core::AgentAuthContextRefreshModelsRequest {
                        auth_context_id: context_id.clone(),
                        expected_context_revision: revision,
                    },
                },
            ),
        )
        .await;

        assert_eq!(
            denied_reader.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(
            denied_approver.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(verified.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(
            failed_refresh.error.as_ref().unwrap().code,
            "test_auth_refresh_failed"
        );
        assert_eq!(source.verify_calls.load(Ordering::SeqCst), 1);
        assert_eq!(source.refresh_calls.load(Ordering::SeqCst), 1);

        let encoded_failure = serde_json::to_string(&failed_refresh).unwrap();
        assert!(!encoded_failure.contains("auth-token-sentinel"));
        assert!(!encoded_failure.contains("/home/private-agent-state"));
        assert!(!encoded_failure.contains(&controller.auth_token));

        let connection = open_database(&db_path).unwrap();
        let audits = RemoteAuditRepository::list(
            &connection,
            &RemoteAuditListRequest {
                device_id: Some(controller.device_id),
                limit: Some(50),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.target_kind == RemoteAuditTargetKind::AgentAuthentication
                && record.target_id.as_deref() == Some(context_id.as_str())
                && record.action == RemoteAuditAction::MutationAllowed
        }));
        assert!(audits.iter().any(|record| {
            record.target_kind == RemoteAuditTargetKind::AgentAuthentication
                && record.target_id.as_deref() == Some(context_id.as_str())
                && record.action == RemoteAuditAction::MutationDenied
        }));
        assert!(audits.iter().all(|record| {
            !record.redacted_summary.contains("auth-token-sentinel")
                && !record
                    .redacted_summary
                    .contains("/home/private-agent-state")
                && !record.redacted_summary.contains(&controller.auth_token)
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_authentication_operation_status_is_full_control_and_safe() {
        let (db_path, manager) = test_agent_manager("agent-auth-operation-status");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let approver = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::ApproveOnly,
            "Approver",
        );
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let source = Arc::new(TestAgentAuthContextSource::new());
        let operation_id = source.operation.operation_id.clone();
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_agent_auth_context_source(source.clone());
        let router = build_router_with_dispatcher(dispatcher);
        let query = |auth| {
            RemoteAgentRequest::GetAuthenticationOperation(
                vibex_core::RemoteAgentAuthenticationOperationRequest {
                    auth,
                    operation_id: operation_id.clone(),
                },
            )
        };

        let denied_reader = post_agent(router.clone(), query(reader)).await;
        let denied_approver = post_agent(router.clone(), query(approver)).await;
        let response = post_agent(router, query(controller.clone())).await;

        assert_eq!(
            denied_reader.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(
            denied_approver.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        let encoded = serde_json::to_string(&response).unwrap();
        let payload: vibex_core::RemoteAgentAuthenticationOperationResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(payload.operation, source.operation);
        assert_eq!(source.operation_calls.load(Ordering::SeqCst), 1);
        assert!(!encoded.contains(&controller.auth_token));
        for sentinel in &source.sensitive_execution_state {
            assert!(!encoded.contains(sentinel));
        }

        let connection = open_database(&db_path).unwrap();
        let audits = RemoteAuditRepository::list(
            &connection,
            &RemoteAuditListRequest {
                device_id: Some(controller.device_id),
                limit: Some(50),
            },
        )
        .unwrap();
        assert!(audits.iter().all(|record| {
            record.target_kind != RemoteAuditTargetKind::AgentAuthentication
                || record.action != RemoteAuditAction::MutationAllowed
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_runtime_selection_mutations_require_full_control_before_dispatch() {
        let (db_path, manager) = test_agent_manager("runtime-selection-auth");
        let session = create_mock_session(&manager, "Runtime selection auth").await;
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router = build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager);
        let desired = test_send_request(&session, "selection-auth", "unused").desired_runtime;

        let denied_set = post_agent(
            router.clone(),
            RemoteAgentRequest::SetDesiredRuntime(RemoteAgentSetDesiredRuntimeRequest {
                auth: reader.clone(),
                request: SetDesiredAgentSessionRuntimeRequest {
                    session_id: session.id.clone(),
                    idempotency_key: "selection-auth-set".to_string(),
                    expected_revision: 0,
                    expected_selection_revision: 0,
                    desired,
                    interaction: RuntimeSelectionInteraction::Seamless,
                },
            }),
        )
        .await;
        let denied_cancel = post_agent(
            router.clone(),
            RemoteAgentRequest::CancelRuntimeSwitch(RemoteAgentCancelRuntimeSwitchRequest {
                auth: reader,
                request: CancelAgentSessionRuntimeSwitchRequest {
                    session_id: session.id.clone(),
                    switch_id: RuntimeSwitchId::new(),
                },
            }),
        )
        .await;
        let authorized_without_service = post_agent(
            router,
            RemoteAgentRequest::CancelRuntimeSwitch(RemoteAgentCancelRuntimeSwitchRequest {
                auth: controller,
                request: CancelAgentSessionRuntimeSwitchRequest {
                    session_id: session.id,
                    switch_id: RuntimeSwitchId::new(),
                },
            }),
        )
        .await;

        assert_eq!(denied_set.error.unwrap().code, "remote_permission_denied");
        assert_eq!(
            denied_cancel.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(
            authorized_without_service.error.unwrap().code,
            "remote_agent_runtime_selection_unavailable"
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_runtime_attach_enforces_role_permission_and_device_scoped_detach() {
        let (db_path, manager) = test_agent_manager("runtime-auth-matrix");
        let session = create_mock_session(&manager, "Runtime auth matrix").await;
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let other_reader = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::ReadOnly,
            "Other reader",
        );
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let backend = Arc::new(TestRuntimeBackend::new(true));
        let lifecycle = Arc::new(
            RuntimeLifecycleService::new(backend.clone(), RuntimeLifecycleConfig::default())
                .unwrap(),
        );
        let mut capabilities = RemoteCapabilitySummary::with_agent_sessions();
        capabilities.supports_runtime_lifecycle = true;
        let dispatcher = RemoteDispatcher {
            state: RemoteRouterState {
                config: RemoteServiceConfig::loopback_disabled(),
                capabilities,
                agent_manager: Some(manager),
                timeline_display_settings: None,
                composer_drafts: None,
                runtime_selection: None,
                runtime_lifecycle: Some(lifecycle.clone()),
                message_submission: None,
                runtime_catalog: None,
                runtime_probes: None,
                agent_usage: None,
                mcp_app_bridge: None,
                agent_auth_contexts: None,
                scheduled_tasks: None,
                automation: None,
                management_snapshot: None,
                agent_install: None,
                composer_commands: None,
                recovery: None,
                lan_pairing: None,
                pairing_publications: None,
                sidebar_organization: None,
                team_service: None,
                bot_service: None,
                forge_service: None,
                browser_source: None,
                phone_source: None,
                computer_source: None,
                office_source: None,
                pdf_source: None,
                data_source: None,
                archive_source: None,
                media_source: None,
                plugin_home_dir: None,
                plugin_change_observer: None,
                workbench: None,
                provider: None,
                catalog: Arc::default(),
            },
        };
        let router = build_router_with_dispatcher(dispatcher);

        let viewer_client = RuntimeClientId::new();
        let viewer = post_agent(
            router.clone(),
            RemoteAgentRequest::AttachRuntime(RemoteAgentAttachRuntimeRequest {
                auth: reader.clone(),
                request: AttachRuntimeRequest {
                    session_id: session.id.clone(),
                    client_id: viewer_client.clone(),
                    role: RuntimeLeaseRole::Viewer,
                },
            }),
        )
        .await;
        let viewer: RemoteAgentAttachRuntimeResponse =
            serde_json::from_value(viewer.payload.unwrap()).unwrap();
        assert!(viewer.response.lease_id.is_some());
        assert_eq!(backend.materialize_calls.load(Ordering::SeqCst), 0);

        backend.evict();
        let denied_owner = post_agent(
            router.clone(),
            RemoteAgentRequest::AttachRuntime(RemoteAgentAttachRuntimeRequest {
                auth: reader.clone(),
                request: AttachRuntimeRequest {
                    session_id: session.id.clone(),
                    client_id: RuntimeClientId::new(),
                    role: RuntimeLeaseRole::Owner,
                },
            }),
        )
        .await;
        assert_eq!(denied_owner.error.unwrap().code, "remote_permission_denied");
        assert_eq!(backend.materialize_calls.load(Ordering::SeqCst), 0);

        let forged = post_agent(
            router.clone(),
            RemoteAgentRequest::AttachRuntime(RemoteAgentAttachRuntimeRequest {
                auth: reader,
                request: AttachRuntimeRequest {
                    session_id: session.id.clone(),
                    client_id: RuntimeClientId::new(),
                    role: RuntimeLeaseRole::BackgroundWorker,
                },
            }),
        )
        .await;
        assert_eq!(
            forged.error.unwrap().code,
            "runtime_lease_internal_role_forbidden"
        );
        assert_eq!(backend.materialize_calls.load(Ordering::SeqCst), 0);

        let owner_client = RuntimeClientId::new();
        let owner = post_agent(
            router.clone(),
            RemoteAgentRequest::AttachRuntime(RemoteAgentAttachRuntimeRequest {
                auth: controller.clone(),
                request: AttachRuntimeRequest {
                    session_id: session.id.clone(),
                    client_id: owner_client.clone(),
                    role: RuntimeLeaseRole::Owner,
                },
            }),
        )
        .await;
        let owner: RemoteAgentAttachRuntimeResponse =
            serde_json::from_value(owner.payload.unwrap()).unwrap();
        assert!(owner.response.lease_id.is_some());
        assert_eq!(backend.materialize_calls.load(Ordering::SeqCst), 1);

        let isolated = post_agent(
            router.clone(),
            RemoteAgentRequest::DetachRuntime(RemoteAgentDetachRuntimeRequest {
                auth: other_reader,
                request: DetachRuntimeRequest {
                    session_id: session.id.clone(),
                    client_id: owner_client.clone(),
                },
            }),
        )
        .await;
        let isolated: RemoteAgentDetachRuntimeResponse =
            serde_json::from_value(isolated.payload.unwrap()).unwrap();
        assert!(!isolated.response.released);

        let detached = post_agent(
            router,
            RemoteAgentRequest::DetachRuntime(RemoteAgentDetachRuntimeRequest {
                auth: controller,
                request: DetachRuntimeRequest {
                    session_id: session.id,
                    client_id: owner_client,
                },
            }),
        )
        .await;
        let detached: RemoteAgentDetachRuntimeResponse =
            serde_json::from_value(detached.payload.unwrap()).unwrap();
        assert!(detached.response.released);
        lifecycle.stop().await.unwrap();
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn in_process_dispatcher_matches_http_agent_dispatch() {
        let (db_path, manager) = test_agent_manager("dispatcher");
        let session = create_mock_session(&manager, "Remote dispatcher").await;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let config = RemoteServiceConfig::loopback_disabled();
        let router = build_router_with_agent(config.clone(), manager.clone());
        let dispatcher = RemoteDispatcher::with_agent_manager(config, manager);
        let correlation_id = CorrelationId::new();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession)
            .with_correlation_id(correlation_id.clone())
            .with_payload(
                serde_json::to_value(RemoteAgentRequest::ListSessions(
                    RemoteAgentSessionListRequest {
                        auth,
                        include_archived: Some(false),
                        timeline_limit: Some(10),
                    },
                ))
                .unwrap(),
            );

        let http_response = post_envelope(router, "/api/agent", request.clone()).await;
        let direct_response = dispatcher.dispatch(request.clone()).await;
        let http_payload: RemoteAgentSessionListResponse =
            serde_json::from_value(http_response.payload.clone().unwrap()).unwrap();
        let direct_payload: RemoteAgentSessionListResponse =
            serde_json::from_value(direct_response.payload.clone().unwrap()).unwrap();

        assert_eq!(http_response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(direct_response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(http_response.request_id, request.request_id);
        assert_eq!(direct_response.request_id, request.request_id);
        assert_eq!(http_response.correlation_id, Some(correlation_id.clone()));
        assert_eq!(direct_response.correlation_id, Some(correlation_id));
        assert_eq!(http_payload.sessions.len(), 1);
        assert_eq!(direct_payload.sessions.len(), 1);
        assert_eq!(http_payload.sessions[0].session.id, session.id);
        assert_eq!(direct_payload.sessions[0].session.id, session.id);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn websocket_agent_operation_uses_authenticated_dispatch() {
        let (db_path, manager) = test_agent_manager("ws-agent");
        let session = create_mock_session(&manager, "Remote websocket").await;
        append_mock_timeline(&manager, &session, "hello websocket catch-up");
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Browser");
        let url = spawn_ws_agent_server(manager).await;
        let (mut client, _) = connect_async(url).await.unwrap();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession).with_payload(
            serde_json::to_value(RemoteAgentRequest::CatchUp(RemoteAgentCatchUpRequest {
                auth,
                cursors: vec![RemoteAgentTimelineCursor {
                    session_id: session.id.clone(),
                    after_sequence: 0,
                }],
                limit: Some(100),
                max_bytes: None,
            }))
            .unwrap(),
        );
        let request_id = request.request_id.clone();

        client
            .send(ClientMessage::Text(
                serde_json::to_string(&request).unwrap().into(),
            ))
            .await
            .unwrap();

        let message = client.next().await.unwrap().unwrap();
        let response: RemoteResponseEnvelope =
            serde_json::from_str(message.into_text().unwrap().as_ref()).unwrap();
        let payload: RemoteAgentCatchUpResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(response.request_id, request_id);
        assert!(!payload.events.is_empty());
        assert_eq!(payload.next_cursors[0].session_id, session.id);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_workbench_read_only_reads_workspace_file() {
        let (db_path, manager) = test_agent_manager("workbench-read");
        let workspace_root = temp_workspace_root("read");
        std::fs::create_dir_all(workspace_root.join("src")).unwrap();
        std::fs::write(workspace_root.join("src/lib.rs"), "pub fn marker() {}\n").unwrap();
        let workspace_id = ensure_workspace(&db_path, &workspace_root).id;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let response = post_workbench(
            router,
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::FileRead(RemoteFileReadRequest {
                auth,
                request: FileReadRequest {
                    workspace_id,
                    path: "src/lib.rs".to_string(),
                    max_bytes: Some(1024),
                    encoding_override: None,
                },
            }),
        )
        .await;
        let payload: RemoteFileReadResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();

        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(payload.file.path, "src/lib.rs");
        assert_eq!(
            payload.file.content.as_deref(),
            Some("pub fn marker() {}\n")
        );

        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
    }

    /// Directory browsing rides the workbench RPC as a read: a paired device —
    /// including a read-only one — may list the authority's browse roots, and
    /// the answer is the same listing the picker renders.
    #[tokio::test]
    async fn remote_workbench_read_only_browses_authority_directories() {
        let (db_path, manager) = test_agent_manager("workbench-browse");
        let browse_root = temp_workspace_root("browse");
        std::fs::create_dir_all(browse_root.join("projects")).unwrap();
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new())
                .with_browse_roots(vec![browse_root.clone()]),
        );

        let response = post_workbench(
            router,
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::BrowseDirectories(RemoteWorkbenchBrowseDirectoriesRequest {
                auth,
                path: None,
            }),
        )
        .await;

        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        let payload: RemoteWorkbenchBrowseDirectoriesResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(
            payload.listing.path,
            browse_root.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(payload.listing.entries.len(), 1);
        assert_eq!(payload.listing.entries[0].name, "projects");

        cleanup_db(db_path);
        cleanup_workspace(browse_root);
    }

    #[tokio::test]
    async fn remote_workbench_workspace_delete_is_full_control_only_and_removes_listing() {
        let (db_path, manager) = test_agent_manager("workbench-delete");
        let workspace_root = temp_workspace_root("delete");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let workspace = ensure_workspace(&db_path, &workspace_root);
        let full_auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let reader_auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let before = post_workbench(
            router.clone(),
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::ListWorkspaces(
                vibex_core::RemoteWorkbenchListWorkspacesRequest {
                    auth: full_auth.clone(),
                },
            ),
        )
        .await;
        let before_payload: vibex_core::RemoteWorkbenchListWorkspacesResponse =
            serde_json::from_value(before.payload.unwrap()).unwrap();
        assert!(
            before_payload
                .workspaces
                .iter()
                .any(|summary| summary.workspace.id == workspace.id)
        );

        let denied = post_workbench(
            router.clone(),
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::DeleteWorkspace(
                vibex_core::RemoteWorkbenchDeleteWorkspaceRequest {
                    auth: reader_auth,
                    workspace_id: workspace.id.clone(),
                },
            ),
        )
        .await;
        assert_eq!(denied.status, RemoteEnvelopeStatus::Error);
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");

        let deleted = post_workbench(
            router.clone(),
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::DeleteWorkspace(
                vibex_core::RemoteWorkbenchDeleteWorkspaceRequest {
                    auth: full_auth.clone(),
                    workspace_id: workspace.id.clone(),
                },
            ),
        )
        .await;
        let deleted_payload: vibex_core::RemoteWorkbenchDeleteWorkspaceResponse =
            serde_json::from_value(deleted.payload.unwrap()).unwrap();
        assert_eq!(deleted.status, RemoteEnvelopeStatus::Ok);
        assert!(deleted_payload.deleted);

        let after = post_workbench(
            router,
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::ListWorkspaces(
                vibex_core::RemoteWorkbenchListWorkspacesRequest { auth: full_auth },
            ),
        )
        .await;
        let after_payload: vibex_core::RemoteWorkbenchListWorkspacesResponse =
            serde_json::from_value(after.payload.unwrap()).unwrap();
        assert!(
            !after_payload
                .workspaces
                .iter()
                .any(|summary| summary.workspace.id == workspace.id)
        );

        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
    }

    #[tokio::test]
    async fn list_workspaces_reads_live_branch_and_cached_dirty_without_git_status_writes() {
        let (db_path, manager) = test_agent_manager("list-workspaces-fast-git");
        let cached_root = temp_workspace_root("list-workspaces-cached");
        let fresh_root = temp_workspace_root("list-workspaces-fresh");
        std::fs::create_dir_all(cached_root.join(".git")).unwrap();
        std::fs::write(
            cached_root.join(".git").join("HEAD"),
            "ref: refs/heads/feat/fast-list\n",
        )
        .unwrap();
        std::fs::create_dir_all(fresh_root.join(".git")).unwrap();
        std::fs::write(
            fresh_root.join(".git").join("HEAD"),
            "ref: refs/heads/main\n",
        )
        .unwrap();

        let cached_ws = ensure_workspace(&db_path, &cached_root);
        let fresh_ws = ensure_workspace(&db_path, &fresh_root);
        {
            let conn = open_migrated_database(&db_path).unwrap();
            GitSnapshotRepository::upsert(
                &conn,
                &cached_ws.id,
                Some("stale-branch"),
                None,
                true,
                2,
                1_000,
            )
            .unwrap();
        }
        let auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let response = post_workbench(
            router,
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::ListWorkspaces(
                vibex_core::RemoteWorkbenchListWorkspacesRequest { auth },
            ),
        )
        .await;
        assert_eq!(response.status, RemoteEnvelopeStatus::Ok);
        let payload: vibex_core::RemoteWorkbenchListWorkspacesResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();

        let cached_summary = payload
            .workspaces
            .iter()
            .find(|summary| summary.workspace.id == cached_ws.id)
            .expect("cached workspace present");
        assert_eq!(
            cached_summary.git_branch.as_deref(),
            Some("feat/fast-list"),
            "ListWorkspaces should read the live branch directly from .git/HEAD"
        );
        assert!(cached_summary.git_dirty);
        assert!(cached_summary.aggregate_status.git_dirty);

        let fresh_summary = payload
            .workspaces
            .iter()
            .find(|summary| summary.workspace.id == fresh_ws.id)
            .expect("fresh workspace present");
        assert_eq!(fresh_summary.git_branch.as_deref(), Some("main"));
        assert!(!fresh_summary.git_dirty);

        // Confirm ListWorkspaces stayed read-only and did not write a new
        // snapshot row for `fresh_ws`.
        let conn = open_migrated_database(&db_path).unwrap();
        let dirty = GitSnapshotRepository::dirty_workspace_ids(&conn).unwrap();
        assert!(dirty.contains(cached_ws.id.as_str()));
        assert!(!dirty.contains(fresh_ws.id.as_str()));

        cleanup_db(db_path);
        cleanup_workspace(cached_root);
        cleanup_workspace(fresh_root);
    }

    /// The dispatcher's own authorization helpers answer from the connection
    /// scope the gateway sets around an RPC: reads are counted, mutations are
    /// audited per call exactly as before.
    #[tokio::test]
    async fn connection_scope_aggregates_dispatcher_reads_and_keeps_mutations_per_call() {
        let (db_path, manager) = test_agent_manager("connection-scope");
        let workspace_root = temp_workspace_root("connection-scope");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let workspace = ensure_workspace(&db_path, &workspace_root);
        let auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let dispatcher = RemoteDispatcher::with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );
        let connection = {
            let conn = open_migrated_database(&db_path).unwrap();
            connection_auth::ConnectionAuth::establish(&conn, &db_path, &auth).unwrap()
        };
        let scoped = |request: RemoteRequestEnvelope, read_only: bool| {
            connection_auth::run_scoped(
                Some(connection.clone()),
                read_only,
                dispatcher.dispatch(request),
            )
        };

        let mut read_ids = Vec::new();
        for _ in 0..3 {
            let request = RemoteRequestEnvelope::new(RemoteOperationKind::WorkspaceFile)
                .with_payload(
                    serde_json::to_value(RemoteWorkbenchRequest::ListWorkspaces(
                        vibex_core::RemoteWorkbenchListWorkspacesRequest { auth: auth.clone() },
                    ))
                    .unwrap(),
                );
            read_ids.push(request.request_id.clone());
            assert_eq!(scoped(request, true).await.status, RemoteEnvelopeStatus::Ok);
        }
        for _ in 0..2 {
            let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession)
                .with_payload(
                    serde_json::to_value(RemoteAgentRequest::ListSessions(
                        RemoteAgentSessionListRequest {
                            auth: auth.clone(),
                            include_archived: Some(false),
                            timeline_limit: Some(0),
                        },
                    ))
                    .unwrap(),
                );
            read_ids.push(request.request_id.clone());
            assert_eq!(scoped(request, true).await.status, RemoteEnvelopeStatus::Ok);
        }
        let delete = RemoteRequestEnvelope::new(RemoteOperationKind::WorkspaceFile).with_payload(
            serde_json::to_value(RemoteWorkbenchRequest::DeleteWorkspace(
                vibex_core::RemoteWorkbenchDeleteWorkspaceRequest {
                    auth: auth.clone(),
                    workspace_id: workspace.id.clone(),
                },
            ))
            .unwrap(),
        );
        let delete_id = delete.request_id.clone();
        assert_eq!(scoped(delete, false).await.status, RemoteEnvelopeStatus::Ok);

        let audits = |conn: &DbConnection| {
            RemoteAuditRepository::list(
                conn,
                &RemoteAuditListRequest {
                    device_id: Some(auth.device_id.clone()),
                    limit: Some(100),
                },
            )
            .unwrap()
        };
        let conn = open_migrated_database(&db_path).unwrap();
        let rows = audits(&conn);
        assert!(rows.iter().all(|row| {
            row.request_id
                .as_ref()
                .is_none_or(|request_id| !read_ids.contains(request_id))
        }));
        assert!(
            rows.iter()
                .all(|row| row.action != RemoteAuditAction::DeviceAuthenticated)
        );
        assert!(rows.iter().any(|row| {
            row.request_id.as_ref() == Some(&delete_id)
                && row.action == RemoteAuditAction::PermissionAllowed
        }));

        connection.flush().unwrap();
        let rows = audits(&conn);
        let counted = |target: &str| {
            rows.iter()
                .filter(|row| row.request_id.is_none() && row.target_id.as_deref() == Some(target))
                .map(|row| row.event_count)
                .sum::<u32>()
        };
        assert_eq!(counted("ReadProject"), 3);
        assert_eq!(counted("ReadAgentSession"), 2);

        drop(conn);
        drop(connection);
        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
    }

    #[tokio::test]
    async fn remote_workbench_worktree_reads_use_the_injected_authority() {
        let (db_path, manager) = test_agent_manager("worktree-read");
        let workspace_root = temp_workspace_root("worktree-read");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let workspace = ensure_workspace(&db_path, &workspace_root);
        let repository_identity = vibex_core::GitRepositoryIdentity {
            repository_root: vibex_git::canonical_path_identity(workspace_root.join("repository")),
            git_common_dir: vibex_git::canonical_path_identity(workspace_root.join("private.git")),
            comparison_key: format!("private-repository:{}", workspace_root.display()),
        };
        let eligibility = vibex_core::GitProjectEligibility {
            project_id: workspace.project_id.clone(),
            project_canonical_path: vibex_git::canonical_path_identity(&workspace_root),
            state: vibex_core::GitProjectEligibilityState::Eligible,
            repository_identity: Some(repository_identity.clone()),
            current_branch: Some("main".to_string()),
            default_base_ref: Some("main".to_string()),
            selectable_base_refs: vec!["main".to_string()],
            observed_head: Some("a".repeat(40)),
            revision: "test-worktree-eligibility".to_string(),
            disabled_reason: None,
        };
        let worktree_id = RequestId::new();
        let operation_id = RequestId::new();
        let worktree_path = workspace_root.join("private-worktree");
        let managed = vibex_core::GitManagedWorktreeRecord {
            worktree_id: worktree_id.clone(),
            project_id: workspace.project_id.clone(),
            workspace_id: Some(workspace.id.clone()),
            repo_root: workspace_root.join("repository").display().to_string(),
            worktree_path: worktree_path.display().to_string(),
            repository_identity: Some(repository_identity.clone()),
            worktree_path_identity: Some(vibex_git::canonical_path_identity(&worktree_path)),
            branch: Some("feature/remote".to_string()),
            origin_workspace_id: Some(workspace.id.clone()),
            base_ref: Some("main".to_string()),
            base_head: Some("a".repeat(40)),
            target_workspace_id: Some(workspace.id.clone()),
            target_branch: Some("main".to_string()),
            head: Some("b".repeat(40)),
            status: vibex_core::GitManagedWorktreeStatus::Active,
            reconciliation_state: vibex_core::GitWorktreeReconciliationState::Consistent,
            diagnostic: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            closed_at_ms: None,
        };
        let operation = vibex_core::GitWorktreeOperationRecord {
            operation_id,
            project_id: workspace.project_id.clone(),
            source_workspace_id: Some(workspace.id.clone()),
            target_workspace_id: Some(workspace.id.clone()),
            operation: vibex_core::GitWorktreeOperationKind::MergeBack,
            status: vibex_core::GitWorktreeOperationStatus::Queued,
            worktree_path: Some(worktree_path.display().to_string()),
            branch: Some("feature/remote".to_string()),
            base_ref: Some("main".to_string()),
            head_before: Some("a".repeat(40)),
            head_after: None,
            error: None,
            detail: vibex_core::GitWorktreeOperationDetail {
                idempotency_key: Some("private-idempotency".to_string()),
                request_fingerprint: Some("private-fingerprint".to_string()),
                repository_identity: Some(repository_identity),
                source_path_identity: Some(vibex_git::canonical_path_identity(&worktree_path)),
                target_path_identity: Some(vibex_git::canonical_path_identity(&workspace_root)),
                lock_keys: vec![vibex_core::GitWorktreeLockKey {
                    kind: vibex_core::GitWorktreeLockKind::Repository,
                    key: format!("private-lock:{}", workspace_root.display()),
                }],
                preflight_revision: Some("private-preflight".to_string()),
                lease_owner: Some("private-lease-owner".to_string()),
                lease_expires_at_ms: Some(99),
                queue_key: Some("private-queue-key".to_string()),
                queue_position: Some(2),
                ..vibex_core::GitWorktreeOperationDetail::default()
            },
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let snapshot = vibex_core::GitWorktreeLifecycleSnapshot {
            workspace_id: workspace.id.clone(),
            eligibility: eligibility.clone(),
            managed_worktrees: vec![managed],
            operations: vec![operation],
            readiness: vec![vibex_core::GitWorktreeReadinessRecord {
                worktree_id,
                workspace_id: workspace.id.clone(),
                state: vibex_core::GitWorktreeReadinessState::ReadyToMerge,
                source_head: "b".repeat(40),
                dirty_fingerprint: "private-dirty-fingerprint".to_string(),
                target_workspace_id: workspace.id.clone(),
                target_branch: "main".to_string(),
                checks: vec![vibex_core::GitWorktreeCheckRecord {
                    command: format!(
                        "private-check --workspace {} --token secret",
                        workspace_root.display()
                    ),
                    outcome: vibex_core::GitWorktreeCheckOutcome::Passed,
                    recorded_at_ms: 42,
                }],
                revision: "readiness-revision".to_string(),
                updated_at_ms: 43,
            }],
            diagnostics: Vec::new(),
            revision: "test-worktree-snapshot".to_string(),
        };
        let source = Arc::new(TestWorktreeSnapshotSource {
            eligibility: eligibility.clone(),
            snapshot: snapshot.clone(),
        });
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new())
                .with_worktree_snapshot_source(source),
        );

        let eligibility_response = post_workbench(
            router.clone(),
            RemoteOperationKind::Git,
            RemoteWorkbenchRequest::GitWorktreeEligibility(
                vibex_core::RemoteGitWorktreeEligibilityRequest {
                    auth: auth.clone(),
                    workspace_id: workspace.id.clone(),
                },
            ),
        )
        .await;
        let eligibility_payload: vibex_core::RemoteGitWorktreeEligibilityResponse =
            serde_json::from_value(eligibility_response.payload.unwrap()).unwrap();
        assert_eq!(eligibility_response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(
            eligibility_payload.eligibility,
            sanitize_remote_worktree_eligibility(eligibility)
        );

        let snapshot_response = post_workbench(
            router,
            RemoteOperationKind::Git,
            RemoteWorkbenchRequest::GitWorktreeSnapshot(
                vibex_core::RemoteGitWorktreeSnapshotRequest {
                    auth,
                    workspace_id: workspace.id.clone(),
                },
            ),
        )
        .await;
        let snapshot_payload: vibex_core::RemoteGitWorktreeSnapshotResponse =
            serde_json::from_value(snapshot_response.payload.unwrap()).unwrap();
        assert_eq!(snapshot_response.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(
            snapshot_payload.snapshot,
            sanitize_remote_worktree_snapshot(snapshot)
        );
        let encoded = serde_json::to_string(&snapshot_payload).unwrap();
        assert!(!encoded.contains(workspace_root.to_string_lossy().as_ref()));
        for private_value in [
            "private-idempotency",
            "private-fingerprint",
            "private-preflight",
            "private-lease-owner",
            "private-queue-key",
            "private-lock",
            "private-check",
            "--token secret",
        ] {
            assert!(!encoded.contains(private_value));
        }
        assert_eq!(
            snapshot_payload.snapshot.operations[0]
                .detail
                .queue_position,
            Some(2)
        );
        assert_eq!(
            snapshot_payload.snapshot.readiness[0].checks[0].command,
            "recorded-check"
        );
        assert_eq!(
            snapshot_payload.snapshot.readiness[0].checks[0].outcome,
            vibex_core::GitWorktreeCheckOutcome::Passed
        );
        assert_eq!(
            snapshot_payload.snapshot.readiness[0].checks[0].recorded_at_ms,
            42
        );
        assert!(
            !snapshot_payload.snapshot.managed_worktrees[0]
                .worktree_path_identity
                .as_ref()
                .unwrap()
                .exists
        );

        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
    }

    #[test]
    fn terminal_list_restores_one_missing_open_terminal_and_retires_the_rest() {
        let (db_path, _manager) = test_agent_manager("terminal-restore");
        let workspace_root = temp_workspace_root("terminal-restore");
        let nested_cwd = workspace_root.join("src");
        std::fs::create_dir_all(&workspace_root).unwrap();
        std::fs::create_dir_all(&nested_cwd).unwrap();
        let workspace = ensure_workspace(&db_path, &workspace_root);
        let now = unix_timestamp_ms();
        let running_terminal_id = TerminalId::new();
        let stale_terminal_id = TerminalId::new();
        #[cfg(target_os = "windows")]
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        #[cfg(not(target_os = "windows"))]
        let shell = "/bin/sh".to_string();
        let stored_running_terminal = TerminalSession {
            id: running_terminal_id.clone(),
            workspace_id: workspace.id.clone(),
            title: "running shell".to_string(),
            shell: shell.clone(),
            cwd: nested_cwd.to_string_lossy().to_string(),
            rows: 24,
            cols: 80,
            status: TerminalStatus::Running,
            created_at_ms: now,
            updated_at_ms: now,
            closed_at_ms: None,
        };
        let stored_stale_terminal = TerminalSession {
            id: stale_terminal_id.clone(),
            workspace_id: workspace.id.clone(),
            title: "old stale shell".to_string(),
            shell,
            cwd: workspace.root_path.clone(),
            rows: 30,
            cols: 100,
            status: TerminalStatus::Stale,
            created_at_ms: now,
            updated_at_ms: now,
            closed_at_ms: Some(now),
        };
        // A second ghost: what a runtime killed twice leaves behind. Only the
        // newest is brought back.
        let older_ghost = TerminalSession {
            id: TerminalId::new(),
            title: "older ghost".to_string(),
            created_at_ms: now - 1_000,
            updated_at_ms: now - 1_000,
            ..stored_running_terminal.clone()
        };
        {
            let mut conn = open_database(&db_path).unwrap();
            apply_migrations(&mut conn).unwrap();
            TerminalSessionRepository::upsert(&conn, &older_ghost).unwrap();
            TerminalSessionRepository::upsert(&conn, &stored_running_terminal).unwrap();
            TerminalSessionRepository::upsert(&conn, &stored_stale_terminal).unwrap();
        }
        let runtime = RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new());

        let listed = terminal_list_for_workspace(&runtime, &workspace.id).unwrap();

        // The row that still said `Running` is the one shell brought back, at
        // the directory it recorded.
        let recovered_running = listed
            .iter()
            .find(|session| session.id == running_terminal_id)
            .expect("the running row is restored");
        assert_eq!(recovered_running.status, TerminalStatus::Running);
        assert_eq!(
            recovered_running.cwd,
            nested_cwd
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .to_string()
        );
        assert!(recovered_running.closed_at_ms.is_none());
        runtime
            .terminals
            .snapshot(&running_terminal_id)
            .expect("the restored terminal has a live PTY");
        // The stale row is not a second shell: its process is long gone, so it
        // is retired rather than started again.
        assert!(
            !listed.iter().any(|session| session.id == stale_terminal_id),
            "a stale row must not become another live tab"
        );
        let conn = open_database(&db_path).unwrap();
        let persisted = TerminalSessionRepository::list(&conn, &workspace.id).unwrap();
        assert_eq!(
            persisted
                .iter()
                .filter(|session| session.status == TerminalStatus::Running)
                .count(),
            1,
            "one listing restores one shell, not one per row"
        );
        // The older ghost is retired: two rows cannot become two shells.
        let retired_ghost = persisted
            .iter()
            .find(|session| session.id == older_ghost.id)
            .expect("the older ghost is kept as a record");
        assert_eq!(retired_ghost.status, TerminalStatus::Killed);
        assert!(retired_ghost.closed_at_ms.is_some());
        // The stale row keeps its own status: it was never a candidate for
        // restoring, so nothing about it changed.
        let stale = persisted
            .iter()
            .find(|session| session.id == stale_terminal_id)
            .expect("the stale row is kept as a record");
        assert_eq!(stale.status, TerminalStatus::Stale);

        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
    }

    #[tokio::test]
    async fn remote_workbench_read_only_denies_file_git_and_terminal_mutations_with_redacted_audit()
    {
        let (db_path, manager) = test_agent_manager("workbench-deny");
        let workspace_root = temp_workspace_root("deny");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let workspace_id = ensure_workspace(&db_path, &workspace_root).id;
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let file_response = post_workbench(
            router.clone(),
            RemoteOperationKind::WorkspaceFile,
            RemoteWorkbenchRequest::FileWrite(RemoteFileWriteRequest {
                auth: auth.clone(),
                request: FileWriteRequest {
                    workspace_id: workspace_id.clone(),
                    path: "secret.txt".to_string(),
                    content: "payload token secret should not be audited".to_string(),
                    create_if_missing: true,
                    expected_revision: None,
                    encoding: None,
                    line_ending: None,
                },
            }),
        )
        .await;
        let git_response = post_workbench(
            router.clone(),
            RemoteOperationKind::Git,
            RemoteWorkbenchRequest::GitStage(RemoteGitStageRequest {
                auth: auth.clone(),
                request: GitStageRequest {
                    workspace_id: workspace_id.clone(),
                    paths: vec!["secret.txt".to_string()],
                },
            }),
        )
        .await;
        let terminal_response = post_workbench(
            router,
            RemoteOperationKind::Terminal,
            RemoteWorkbenchRequest::TerminalWrite(RemoteTerminalWriteRequest {
                auth: auth.clone(),
                request: TerminalWriteRequest {
                    terminal_id: TerminalId::new(),
                    data: "terminal token secret should not be audited".to_string(),
                },
            }),
        )
        .await;

        assert_eq!(
            file_response.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(git_response.error.unwrap().code, "remote_permission_denied");
        assert_eq!(
            terminal_response.error.unwrap().code,
            "remote_permission_denied"
        );
        assert!(!workspace_root.join("secret.txt").exists());

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(auth.device_id),
                limit: Some(50),
            },
        )
        .unwrap();

        assert!(
            audits
                .iter()
                .filter(|record| record.action == RemoteAuditAction::PermissionDenied)
                .count()
                >= 3
        );
        assert!(audits.iter().all(|record| {
            !record.redacted_summary.contains("payload")
                && !record.redacted_summary.contains("terminal")
                && !record.redacted_summary.contains("should not be audited")
                && !record.redacted_summary.contains("secret")
                && !record.redacted_summary.contains(&auth.auth_token)
        }));

        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
    }

    fn project_port_git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    }

    fn project_port_payload(
        kind: &str,
        auth: &RemoteAuthProof,
        request: serde_json::Value,
    ) -> RemoteWorkbenchRequest {
        serde_json::from_value(serde_json::json!({
            "type": kind,
            "data": { "auth": auth, "request": request },
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn project_port_exports_need_full_control_are_bound_and_audited() {
        use base64::Engine as _;
        use vibex_core::project_port::{
            PROJECT_PORT_MANIFEST_PART_ID, ProjectPortChunk, ProjectPortExportState,
            ProjectPortTransferStatus,
        };

        let (db_path, manager) = test_agent_manager("project-port");
        let workspace_root = temp_workspace_root("project-port");
        std::fs::create_dir_all(workspace_root.join("src")).unwrap();
        project_port_git(&workspace_root, &["init", "-q", "-b", "main"]);
        std::fs::write(workspace_root.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        project_port_git(&workspace_root, &["add", "-A"]);
        project_port_git(&workspace_root, &["commit", "-q", "-m", "initial"]);
        std::fs::write(workspace_root.join("notes.txt"), "untracked\n").unwrap();
        let project_id = ensure_workspace(&db_path, &workspace_root).project_id;
        let staging = temp_workspace_root("project-port-staging");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let approver = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::ApproveOnly,
            "Approver",
        );
        let admin = pair_device(&db_path, RemoteDevicePermissionLevel::FullControl, "Admin");
        let other_admin = pair_device(&db_path, RemoteDevicePermissionLevel::FullControl, "Other");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new())
                .with_project_port_staging_root(&staging),
        );
        let start = serde_json::json!({ "projectId": project_id });
        let call = |kind: &'static str, auth: RemoteAuthProof, request: serde_json::Value| {
            let router = router.clone();
            async move {
                post_workbench(
                    router,
                    RemoteOperationKind::WorkspaceFile,
                    project_port_payload(kind, &auth, request),
                )
                .await
            }
        };

        // Read-only and approve-only devices can neither export nor poll.
        for auth in [reader.clone(), approver.clone()] {
            let denied = call("project_port_export_start", auth.clone(), start.clone()).await;
            assert_eq!(denied.error.unwrap().code, "remote_permission_denied");
            let denied = call(
                "project_port_export_status",
                auth,
                serde_json::json!({ "transferId": "6f1c1f5e-2b0a-4c3e-9a7d-0f6f1f0b8e21" }),
            )
            .await;
            assert_eq!(denied.error.unwrap().code, "remote_permission_denied");
        }
        assert!(
            !staging.join("exports").exists()
                || std::fs::read_dir(staging.join("exports"))
                    .unwrap()
                    .next()
                    .is_none()
        );

        let missing = call(
            "project_port_export_start",
            admin.clone(),
            serde_json::json!({ "projectId": vibex_core::ProjectId::new() }),
        )
        .await;
        assert_eq!(missing.error.unwrap().code, "project_not_found");

        let started = call("project_port_export_start", admin.clone(), start).await;
        let transfer: ProjectPortTransferStatus =
            serde_json::from_value(started.payload.expect("export starts")["transfer"].clone())
                .unwrap();
        let transfer_request = serde_json::json!({ "transferId": transfer.transfer_id });
        // Every poll is audited (authentication and permission), so poll
        // slowly enough that the rows below stay in the listed window even
        // when packing is slow on a loaded runner.
        let mut ready = None;
        for _ in 0..600 {
            let polled = call(
                "project_port_export_status",
                admin.clone(),
                transfer_request.clone(),
            )
            .await;
            let status: ProjectPortTransferStatus =
                serde_json::from_value(polled.payload.unwrap()["transfer"].clone()).unwrap();
            if status.state != ProjectPortExportState::Packing {
                ready = Some(status);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let ready = ready.expect("the export finishes packing");
        assert_eq!(ready.state, ProjectPortExportState::Ready, "{ready:?}");

        let chunk_request = serde_json::json!({
            "transferId": transfer.transfer_id,
            "partId": PROJECT_PORT_MANIFEST_PART_ID,
            "chunkIndex": 0,
        });
        let chunk = call(
            "project_port_download_chunk",
            admin.clone(),
            chunk_request.clone(),
        )
        .await;
        let chunk: ProjectPortChunk =
            serde_json::from_value(chunk.payload.unwrap()["chunk"].clone()).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&chunk.data_base64)
            .unwrap();
        let manifest: vibex_core::workspace_snapshot::WorkspaceSnapshotManifest =
            serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            manifest.source.project_id.as_deref(),
            Some(project_id.as_str())
        );

        // A reader cannot use the transfer id; another full-control device is
        // refused by the binding, not by its level.
        let denied = call(
            "project_port_download_chunk",
            reader.clone(),
            chunk_request.clone(),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");
        let foreign = call(
            "project_port_download_chunk",
            other_admin.clone(),
            chunk_request,
        )
        .await;
        assert_eq!(
            foreign.error.unwrap().code,
            "snapshot_transfer_scope_denied"
        );
        let foreign = call(
            "project_port_release",
            other_admin,
            transfer_request.clone(),
        )
        .await;
        assert_eq!(
            foreign.error.unwrap().code,
            "snapshot_transfer_scope_denied"
        );

        let released = call(
            "project_port_release",
            admin.clone(),
            transfer_request.clone(),
        )
        .await;
        assert_eq!(released.payload.unwrap()["released"], true);
        assert!(!staging.join("exports").join(&transfer.transfer_id).exists());
        let gone = call(
            "project_port_export_status",
            admin.clone(),
            transfer_request,
        )
        .await;
        assert_eq!(gone.error.unwrap().code, "snapshot_transfer_expired");

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(admin.device_id.clone()),
                limit: Some(500),
            },
        )
        .unwrap();
        let mutation = |summary: &str, action: RemoteAuditAction| {
            audits
                .iter()
                .any(|record| record.action == action && record.redacted_summary.contains(summary))
        };
        assert!(mutation(
            "Project export: ",
            RemoteAuditAction::MutationAllowed
        ));
        assert!(mutation(
            "Project export: ",
            RemoteAuditAction::MutationDenied
        ));
        assert!(mutation(
            "Project export released",
            RemoteAuditAction::MutationAllowed
        ));
        let denied_reader = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(reader.device_id),
                limit: Some(100),
            },
        )
        .unwrap();
        assert!(
            denied_reader
                .iter()
                .any(|record| record.action == RemoteAuditAction::PermissionDenied)
        );

        cleanup_db(db_path);
        cleanup_workspace(workspace_root);
        cleanup_workspace(staging);
    }

    #[tokio::test]
    async fn remote_provider_management_mutations_are_full_control_only_and_round_trip() {
        let (db_path, manager) = test_agent_manager("provider-management");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let admin = pair_device(&db_path, RemoteDevicePermissionLevel::FullControl, "Admin");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let info_response = router
            .clone()
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let info_body = to_bytes(info_response.into_body(), usize::MAX)
            .await
            .unwrap();
        let info: RemoteServiceInfo = serde_json::from_slice(&info_body).unwrap();
        assert!(info.capabilities.supports_provider_management);

        let create_request = |auth: RemoteAuthProof| {
            RemoteProviderRequest::CreateModelProviderProfile(
                vibex_core::RemoteModelProviderProfileCreateRequest {
                    auth,
                    request: vibex_core::ModelProviderProfileCreateRequest {
                        display_name: "Remote Vendor".to_string(),
                        vendor_hint: None,
                        endpoints: vec![vibex_core::ModelProviderEndpoint {
                            id: "api".to_string(),
                            kind: vibex_core::ModelProviderEndpointKind::Api,
                            url: "https://api.example.test/v1".to_string(),
                            wire_protocol_id: None,
                        }],
                        proxy_policy: vibex_core::ModelProviderProxyPolicy::InheritSystem,
                        credentials: Vec::new(),
                        configured_models: Vec::new(),
                        default_model_id: None,
                        headers: Vec::new(),
                        metadata: Default::default(),
                        status: vibex_core::ModelProviderProfileStatus::Enabled,
                    },
                },
            )
        };
        assert!(RemoteProviderRequest::is_mutation(&create_request(
            reader.clone()
        )));
        let denied = post_provider(router.clone(), create_request(reader.clone())).await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");

        let created = post_provider(router.clone(), create_request(admin.clone())).await;
        let created: vibex_core::RemoteModelProviderProfileResponse =
            serde_json::from_value(created.payload.unwrap()).unwrap();
        assert_eq!(created.profile.display_name, "Remote Vendor");

        let listed = post_provider(
            router.clone(),
            RemoteProviderRequest::ListModelProviderProfiles(
                vibex_core::RemoteModelProviderProfileListRequest {
                    auth: reader.clone(),
                },
            ),
        )
        .await;
        let listed: vibex_core::RemoteModelProviderProfileListResponse =
            serde_json::from_value(listed.payload.unwrap()).unwrap();
        assert!(
            listed
                .profiles
                .iter()
                .any(|profile| profile.id == created.profile.id),
            "read-only devices may list provider storage records"
        );

        let mut renamed = created.profile.clone();
        renamed.display_name = "Renamed Vendor".to_string();
        let updated = post_provider(
            router.clone(),
            RemoteProviderRequest::UpdateModelProviderProfile(
                vibex_core::RemoteModelProviderProfileUpdateRequest {
                    auth: admin.clone(),
                    request: vibex_core::ModelProviderProfileUpdateRequest {
                        profile: renamed,
                        expected_revision: created.profile.revision,
                    },
                },
            ),
        )
        .await;
        let updated: vibex_core::RemoteModelProviderProfileResponse =
            serde_json::from_value(updated.payload.unwrap()).unwrap();
        assert_eq!(updated.profile.display_name, "Renamed Vendor");
        assert_eq!(updated.profile.revision, created.profile.revision + 1);

        let agents = post_provider(
            router.clone(),
            RemoteProviderRequest::ListAgents(vibex_core::RemoteAgentListRequest {
                auth: reader.clone(),
                include_disabled: true,
            }),
        )
        .await;
        let agents: vibex_core::RemoteAgentListResponse =
            serde_json::from_value(agents.payload.unwrap()).unwrap();
        assert!(!agents.agents.is_empty());
        assert!(agents.agents.iter().all(|agent| {
            agent.env.values().all(String::is_empty)
                && agent.native_config_paths.is_empty()
                && agent.diagnostics.is_empty()
        }));

        let secret_request = |auth: RemoteAuthProof| {
            RemoteProviderRequest::MutateProviderCredentialSecret(
                vibex_core::RemoteProviderCredentialSecretMutationRequest::from_request(
                    auth,
                    vibex_core::ProviderCredentialSecretMutationRequest {
                        model_provider_profile_id: created.profile.id.clone(),
                        credential_id: vibex_core::RequestId::new(),
                        touched: false,
                        clear: false,
                        value: Some("never-logged".to_string()),
                    },
                ),
            )
        };
        let debug = format!("{:?}", secret_request(admin.clone()));
        assert!(!debug.contains("never-logged"));
        let denied_secret = post_provider(router.clone(), secret_request(reader.clone())).await;
        assert_eq!(
            denied_secret.error.unwrap().code,
            "remote_permission_denied"
        );
        let untouched = post_provider(router.clone(), secret_request(admin.clone())).await;
        assert!(untouched.error.is_none());

        let audit = RemoteAuditRepository::list(
            &open_database(&db_path).unwrap(),
            &vibex_core::RemoteAuditListRequest {
                device_id: None,
                limit: Some(50),
            },
        )
        .unwrap();
        assert!(audit.iter().any(|record| {
            record.target_kind == RemoteAuditTargetKind::ProviderSettings
                && record
                    .target_id
                    .as_deref()
                    .is_some_and(|target| target.starts_with("model_provider:"))
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_provider_read_only_lists_profiles_and_previews_redacted_injection() {
        let (db_path, manager) = test_agent_manager("provider-read");
        let profile = create_provider_profile(&db_path, "Remote Provider");
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let info_response = router
            .clone()
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let info_body = to_bytes(info_response.into_body(), usize::MAX)
            .await
            .unwrap();
        let info: RemoteServiceInfo = serde_json::from_slice(&info_body).unwrap();
        assert!(info.capabilities.supports_provider_settings);
        assert!(
            info.capabilities
                .live_event_channels
                .contains(&RemoteLiveEventChannel::Provider)
        );

        let agents = post_provider(
            router.clone(),
            RemoteProviderRequest::ListAgentSummaries(
                vibex_core::RemoteAgentConfigSummaryListRequest {
                    auth: auth.clone(),
                    include_disabled: true,
                },
            ),
        )
        .await;
        let agents: vibex_core::RemoteAgentConfigSummaryListResponse =
            serde_json::from_value(agents.payload.unwrap()).unwrap();
        assert!(!agents.agents.is_empty());
        let serialized_agents = serde_json::to_value(&agents).unwrap();
        let agent_objects = serialized_agents["agents"]
            .as_array()
            .expect("agent summaries should serialize as an array");
        assert!(!agent_objects.is_empty());
        for agent in agent_objects {
            let object = agent
                .as_object()
                .expect("agent summary should serialize as an object");
            for private_field in [
                "command",
                "env",
                "params",
                "nativeConfigPaths",
                "diagnostics",
            ] {
                assert!(
                    !object.contains_key(private_field),
                    "agent summary unexpectedly exposed private field {private_field}"
                );
            }
        }

        let list = post_provider(
            router.clone(),
            RemoteProviderRequest::ListProfiles(RemoteProviderProfileListRequest {
                auth: auth.clone(),
            }),
        )
        .await;
        let list_payload: RemoteProviderProfileListResponse =
            serde_json::from_value(list.payload.unwrap()).unwrap();
        assert!(
            list_payload
                .profiles
                .iter()
                .any(|summary| summary.id == profile.id)
        );

        let preview = post_provider(
            router,
            RemoteProviderRequest::PreviewInjection(RemoteProviderInjectionPreviewRequest {
                auth,
                request: ProviderInjectionPreviewRequest {
                    provider_profile_id: profile.id.clone(),
                    project_id: None,
                    workspace_id: None,
                    session_id: None,
                    persist: true,
                },
            }),
        )
        .await;
        let preview_payload: RemoteProviderInjectionPreviewResponse =
            serde_json::from_value(preview.payload.unwrap()).unwrap();
        assert_eq!(preview_payload.preview.profile.id, profile.id);
        assert!(
            preview_payload
                .preview
                .env
                .iter()
                .all(|field| field.value.contains("missing") || field.value.contains("redacted"))
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_provider_projection_exposes_exact_capability_and_preview() {
        const LOOKUP_SENTINEL: &str = "remote-provider-lookup-must-not-leak";
        const QUERY_SENTINEL: &str = "remote-provider-query-must-not-leak";

        let (db_path, manager) = test_agent_manager("provider-projection");
        let agent_id = AgentId::parse("codex").unwrap();
        let profile = ProviderConfigService::new(db_path.clone())
            .create_profile(ProviderProfileCreateRequest {
                agent_id: Some(agent_id.clone()),
                kind: ProviderKind::Codex,
                display_name: "Remote projection provider".to_string(),
                account_alias: Some("remote-projection".to_string()),
                base_url: Some(format!(
                    "https://api.example.invalid/v1?api_key={QUERY_SENTINEL}"
                )),
                default_model: Some("gpt-5-codex".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions::empty()),
                secret_references: vec![vibex_core::ProviderSecretReferenceCreateRequest {
                    secret_kind: vibex_core::ProviderSecretKind::ApiKey,
                    backend: vibex_core::ProviderSecretBackend::Placeholder,
                    setup_state: vibex_core::ProviderSecretSetupState::Missing,
                    lookup_key: LOOKUP_SENTINEL.to_string(),
                    display_label: "API key".to_string(),
                    redacted_hint: "not configured".to_string(),
                }],
            })
            .unwrap();
        let service = ProviderConfigService::new(db_path.clone());
        let binding = service
            .list_agent_model_provider_bindings(vibex_core::AgentModelProviderBindingListRequest {
                agent_id: Some(agent_id.clone()),
                model_provider_profile_id: None,
            })
            .unwrap()
            .into_iter()
            .find(|binding| binding.legacy_provider_profile_id.as_ref() == Some(&profile.id))
            .unwrap();
        let runtime = service
            .list_agent_runtime_profiles(&agent_id)
            .unwrap()
            .into_iter()
            .find(|runtime| runtime.id == binding.runtime_profile_id)
            .unwrap();
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let capability_response = post_provider(
            router.clone(),
            RemoteProviderRequest::ProjectionCapability(
                vibex_core::RemoteAgentProjectionCapabilityRequest {
                    auth: auth.clone(),
                    request: vibex_core::AgentProviderProjectionCapabilityRequest {
                        runtime_profile_id: runtime.id,
                        binding_id: Some(binding.id.clone()),
                    },
                },
            ),
        )
        .await;
        let capability_value = capability_response.payload.unwrap();
        let capability_json = serde_json::to_string(&capability_value).unwrap();
        let capability: vibex_core::RemoteAgentProjectionCapabilityResponse =
            serde_json::from_value(capability_value).unwrap();
        assert_eq!(
            capability
                .capability
                .descriptor_id
                .as_ref()
                .map(|id| id.as_str()),
            Some(vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID)
        );
        assert_eq!(capability.capability.descriptor_version, "1");
        assert_eq!(
            capability
                .capability
                .model_interfaces
                .iter()
                .map(|interface| interface.wire_protocol_id.as_str())
                .collect::<Vec<_>>(),
            vec![vibex_core::WIRE_PROTOCOL_OPENAI_RESPONSES]
        );
        assert!(!capability_json.contains(LOOKUP_SENTINEL));
        assert!(!capability_json.contains(QUERY_SENTINEL));

        let preview_response = post_provider(
            router,
            RemoteProviderRequest::ProjectionPreview(
                vibex_core::RemoteAgentProjectionPreviewRequest {
                    auth,
                    request: vibex_core::AgentProviderProjectionPreviewRequest {
                        binding_id: binding.id,
                        workspace_key: "remote-workspace".to_string(),
                    },
                },
            ),
        )
        .await;
        let preview_value = preview_response.payload.unwrap();
        let preview_json = serde_json::to_string(&preview_value).unwrap();
        let preview: vibex_core::RemoteAgentProjectionPreviewResponse =
            serde_json::from_value(preview_value).unwrap();
        assert_eq!(
            preview.preview.descriptor_id.as_str(),
            vibex_core::CODEX_PROJECTION_DESCRIPTOR_ID
        );
        assert_eq!(preview.preview.overlay_files.len(), 1);
        assert_eq!(
            preview.preview.overlay_files[0].relative_path,
            "config.toml"
        );
        assert!(!preview_json.contains(LOOKUP_SENTINEL));
        assert!(preview_json.contains(QUERY_SENTINEL));
        assert!(!preview_json.contains("\"content\""));
        assert!(!preview_json.contains("nonSecretEnv"));
        assert!(!preview_json.contains("secretEnv"));
        assert!(!preview_json.contains("/home/"));
        assert!(!preview_json.contains("/tmp/"));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_runtime_probes_enforce_permissions_audit_and_redaction() {
        let (db_path, manager) = test_agent_manager("provider-runtime-probes");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let controller = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let source = Arc::new(TestRuntimeProbeSource::new());
        let initial = source.record();
        let dispatcher = RemoteDispatcher::with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        )
        .with_agent_runtime_probe_source(source.clone());
        let router = build_router_with_dispatcher(dispatcher);

        let get = post_provider(
            router.clone(),
            RemoteProviderRequest::GetRuntimeProbe(vibex_core::RemoteAgentRuntimeProbeGetRequest {
                auth: reader.clone(),
                probe_id: initial.id.clone(),
            }),
        )
        .await;
        let get_json = serde_json::to_string(&get).unwrap();
        let get_payload: vibex_core::RemoteAgentRuntimeProbeGetResponse =
            serde_json::from_value(get.payload.unwrap()).unwrap();
        assert_eq!(get.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(get_payload.probe.unwrap().id, initial.id);

        let list = post_provider(
            router.clone(),
            RemoteProviderRequest::ListRuntimeProbes(
                vibex_core::RemoteAgentRuntimeProbeListRequest {
                    auth: reader.clone(),
                    request: vibex_core::AgentRuntimeProbeListRequest::default(),
                },
            ),
        )
        .await;
        let list_json = serde_json::to_string(&list).unwrap();
        let list_payload: vibex_core::RemoteAgentRuntimeProbeListResponse =
            serde_json::from_value(list.payload.unwrap()).unwrap();
        assert_eq!(list.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(list_payload.probes.len(), 1);
        assert_eq!(source.get_calls.load(Ordering::SeqCst), 1);
        assert_eq!(source.list_calls.load(Ordering::SeqCst), 1);

        let start_request = vibex_core::AgentRuntimeProbeStartRequest {
            runtime_profile_id: initial.request.runtime_profile_id.clone(),
            binding_id: initial.request.binding_id.clone(),
            workspace_key: "remote-probe-workspace".to_string(),
            timeout_ms: vibex_core::MIN_PROBE_TIMEOUT_MS,
            minimal_prompt: false,
        };
        let denied_start = post_provider(
            router.clone(),
            RemoteProviderRequest::StartRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeStartRequest {
                    auth: reader.clone(),
                    request: start_request.clone(),
                },
            ),
        )
        .await;
        let denied_cancel = post_provider(
            router.clone(),
            RemoteProviderRequest::CancelRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeCancelRequest {
                    auth: reader,
                    request: vibex_core::AgentRuntimeProbeCancelRequest {
                        probe_id: initial.id.clone(),
                        expected_revision: initial.revision,
                    },
                },
            ),
        )
        .await;
        assert_eq!(denied_start.error.unwrap().code, "remote_permission_denied");
        assert_eq!(
            denied_cancel.error.unwrap().code,
            "remote_permission_denied"
        );
        assert_eq!(source.start_calls.load(Ordering::SeqCst), 0);
        assert_eq!(source.cancel_calls.load(Ordering::SeqCst), 0);

        let allowed_start = post_provider(
            router.clone(),
            RemoteProviderRequest::StartRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeStartRequest {
                    auth: controller.clone(),
                    request: start_request,
                },
            ),
        )
        .await;
        let start_json = serde_json::to_string(&allowed_start).unwrap();
        let start_payload: vibex_core::RemoteAgentRuntimeProbeStartResponse =
            serde_json::from_value(allowed_start.payload.unwrap()).unwrap();
        assert_eq!(allowed_start.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(source.start_calls.load(Ordering::SeqCst), 1);

        let allowed_cancel = post_provider(
            router,
            RemoteProviderRequest::CancelRuntimeProbe(
                vibex_core::RemoteAgentRuntimeProbeCancelRequest {
                    auth: controller.clone(),
                    request: vibex_core::AgentRuntimeProbeCancelRequest {
                        probe_id: start_payload.probe.id,
                        expected_revision: start_payload.probe.revision,
                    },
                },
            ),
        )
        .await;
        let cancel_json = serde_json::to_string(&allowed_cancel).unwrap();
        let cancel_payload: vibex_core::RemoteAgentRuntimeProbeCancelResponse =
            serde_json::from_value(allowed_cancel.payload.unwrap()).unwrap();
        assert_eq!(allowed_cancel.status, RemoteEnvelopeStatus::Ok);
        assert_eq!(
            cancel_payload.probe.status,
            vibex_core::AgentRuntimeProbeStatus::Cancelled
        );
        assert_eq!(source.cancel_calls.load(Ordering::SeqCst), 1);

        let serialized = [get_json, list_json, start_json, cancel_json].join("\n");
        for sentinel in &source.sensitive_execution_state {
            assert!(!serialized.contains(sentinel), "leaked {sentinel}");
        }
        assert!(!serialized.contains(&controller.auth_token));
        assert!(!serialized.contains("\"command\""));
        assert!(!serialized.contains("\"overlayContent\""));
        assert!(!serialized.contains("\"nativeSessionId\""));
        assert!(!serialized.contains("/home/"));
        assert!(!serialized.contains("/tmp/"));

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(controller.device_id),
                limit: Some(50),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.target_kind == RemoteAuditTargetKind::ProviderSettings
                && record.target_id.as_deref() == Some("agent_runtime_probe_start")
                && record.action == RemoteAuditAction::MutationAllowed
        }));
        assert!(audits.iter().any(|record| {
            record.target_kind == RemoteAuditTargetKind::ProviderSettings
                && record.target_id.as_deref() == Some("agent_runtime_probe_cancel")
                && record.action == RemoteAuditAction::MutationAllowed
        }));
        assert!(audits.iter().all(|record| {
            record.redacted_summary.len() <= 256
                && source
                    .sensitive_execution_state
                    .iter()
                    .all(|sentinel| !record.redacted_summary.contains(sentinel))
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn remote_provider_health_probes_require_full_control_and_audit_redacted_summary() {
        let (db_path, manager) = test_agent_manager("provider-probes");
        let profile = create_provider_profile(&db_path, "Remote Probe Provider");
        let reader_auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let full_auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "Controller",
        );
        let router = build_router_with_agent_and_workbench(
            RemoteServiceConfig::loopback_disabled(),
            manager,
            RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new()),
        );

        let denied = post_provider(
            router.clone(),
            RemoteProviderRequest::RunHealthProbes(RemoteProviderRunHealthProbesRequest {
                auth: reader_auth.clone(),
                request: ProviderRunHealthProbesRequest {
                    provider_profile_ids: Some(vec![profile.id.clone()]),
                    probe_kinds: Some(vec![ProviderHealthProbeKind::AuthStatus]),
                },
            }),
        )
        .await;
        assert_eq!(denied.error.unwrap().code, "remote_permission_denied");

        let allowed = post_provider(
            router.clone(),
            RemoteProviderRequest::RunHealthProbes(RemoteProviderRunHealthProbesRequest {
                auth: full_auth.clone(),
                request: ProviderRunHealthProbesRequest {
                    provider_profile_ids: Some(vec![profile.id.clone()]),
                    probe_kinds: Some(vec![ProviderHealthProbeKind::AuthStatus]),
                },
            }),
        )
        .await;
        let allowed_payload: RemoteProviderRunHealthProbesResponse =
            serde_json::from_value(allowed.payload.unwrap()).unwrap();
        assert_eq!(allowed.status, RemoteEnvelopeStatus::Ok);
        assert!(!allowed_payload.result.results.is_empty());

        let summaries = post_provider(
            router,
            RemoteProviderRequest::ListHealthSummaries(RemoteProviderHealthSummaryListRequest {
                auth: reader_auth.clone(),
            }),
        )
        .await;
        let summaries_payload: RemoteProviderHealthSummaryListResponse =
            serde_json::from_value(summaries.payload.unwrap()).unwrap();
        assert!(
            summaries_payload
                .summaries
                .iter()
                .any(|summary| summary.profile.id == profile.id)
        );

        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let audits = RemoteAuditRepository::list(
            &conn,
            &RemoteAuditListRequest {
                device_id: Some(full_auth.device_id.clone()),
                limit: Some(50),
            },
        )
        .unwrap();
        assert!(audits.iter().any(|record| {
            record.target_kind == RemoteAuditTargetKind::ProviderSettings
                && record.target_id.as_deref() == Some("provider_run_health_probes")
                && record.action == RemoteAuditAction::MutationAllowed
        }));
        assert!(audits.iter().all(|record| {
            !record.redacted_summary.contains(&full_auth.auth_token)
                && !record.redacted_summary.contains("auth-token")
        }));

        cleanup_db(db_path);
    }

    async fn post_agent(
        router: RemoteRouter,
        payload: RemoteAgentRequest,
    ) -> RemoteResponseEnvelope {
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession)
            .with_payload(serde_json::to_value(payload).unwrap());
        post_envelope(router, "/api/agent", request).await
    }

    async fn post_workbench(
        router: RemoteRouter,
        operation: RemoteOperationKind,
        payload: RemoteWorkbenchRequest,
    ) -> RemoteResponseEnvelope {
        let request = RemoteRequestEnvelope::new(operation)
            .with_payload(serde_json::to_value(payload).unwrap());
        post_envelope(router, "/api/workbench", request).await
    }

    async fn post_provider(
        router: RemoteRouter,
        payload: RemoteProviderRequest,
    ) -> RemoteResponseEnvelope {
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::ProviderSettings)
            .with_payload(serde_json::to_value(payload).unwrap());
        post_envelope(router, "/api/provider", request).await
    }

    async fn post_envelope(
        router: RemoteRouter,
        path: &str,
        request: RemoteRequestEnvelope,
    ) -> RemoteResponseEnvelope {
        let response = router
            .oneshot(
                Request::post(path)
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&request).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn test_agent_manager(label: &str) -> (PathBuf, Arc<AgentManager>) {
        let db_path = temp_db_path(label);
        (
            db_path.clone(),
            Arc::new(AgentManager::new(&db_path).unwrap()),
        )
    }

    async fn create_mock_session(manager: &AgentManager, title: &str) -> vibex_core::AgentSession {
        let mut conn = open_database(manager.database_path()).unwrap();
        apply_migrations(&mut conn).unwrap();
        let workspace_root = format!("/tmp/vibex-remote-agent-{title}");
        std::fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: vibex_core::VibexSessionId::new(),
            title: title.to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        session
    }

    fn test_send_request(
        session: &AgentSession,
        idempotency_key: &str,
        text: &str,
    ) -> SendAgentMessageRequest {
        SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session.id.clone(),
            message_idempotency_key: idempotency_key.to_string(),
            desired_runtime: remote_test_selection(session),
            text: text.to_string(),
            attachments: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        }
    }

    fn remote_test_selection(session: &AgentSession) -> SessionRuntimeSelection {
        remote_test_runtime_selection(session.agent_id.clone())
    }

    fn remote_test_runtime_selection(agent_id: AgentId) -> SessionRuntimeSelection {
        SessionRuntimeSelection::provider(
            agent_id,
            vibex_core::ProviderProfileId::parse("provider_acp_remote_test").unwrap(),
            "mock-remote",
        )
    }

    fn append_mock_timeline(manager: &AgentManager, session: &AgentSession, text: &str) {
        let mut conn = open_database(manager.database_path()).unwrap();
        TimelineRepository::append(
            &mut conn,
            &session.id,
            vibex_core::TimelineSource::User,
            vibex_core::TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: text.to_string(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            vibex_core::TimelineRedactionState::None,
        )
        .unwrap();
        TimelineRepository::append(
            &mut conn,
            &session.id,
            vibex_core::TimelineSource::Agent,
            vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "remote test response".to_string(),
                is_final: true,
            }),
            None,
            None,
            vibex_core::TimelineRedactionState::None,
        )
        .unwrap();
    }

    fn create_provider_profile(db_path: &Path, display_name: &str) -> vibex_core::ProviderProfile {
        ProviderConfigService::new(db_path.to_path_buf())
            .create_profile(ProviderProfileCreateRequest {
                agent_id: None,
                kind: ProviderKind::Codex,
                display_name: display_name.to_string(),
                account_alias: Some("remote-test".to_string()),
                base_url: None,
                default_model: Some("mock-remote".to_string()),
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions::empty()),
                secret_references: Vec::new(),
            })
            .unwrap()
    }

    fn pair_device(
        db_path: &Path,
        permission_level: RemoteDevicePermissionLevel,
        display_name: &str,
    ) -> RemoteAuthProof {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let created = RemoteTrustService::create_pairing_code(
            &conn,
            RemoteCreatePairingCodeRequest {
                permission_level,
                ttl_ms: Some(60_000),
            },
        )
        .unwrap();
        let claimed = RemoteTrustService::claim_pairing_code(
            &conn,
            RemoteClaimPairingCodeRequest {
                pairing_code: created.pairing_code,
                display_name: display_name.to_string(),
                public_key: None,
            },
        )
        .unwrap();

        RemoteAuthProof {
            device_id: claimed.device.device_id,
            auth_token: claimed.auth_token,
        }
    }

    /// A paired client browses the authority's directories inside the roots the
    /// runtime was configured with: directories only, hidden entries excluded,
    /// and a boundary the client cannot climb above.
    #[test]
    fn authority_directory_browse_stays_inside_the_configured_roots() {
        let root = tempfile::tempdir().unwrap();
        let projects = root.path().join("projects");
        std::fs::create_dir_all(projects.join("vibex")).unwrap();
        std::fs::create_dir_all(root.path().join("Alpha")).unwrap();
        std::fs::create_dir_all(root.path().join(".git")).unwrap();
        std::fs::write(root.path().join("notes.txt"), "not a directory").unwrap();
        let canonical_root = root.path().canonicalize().unwrap();

        let runtime = RemoteWorkbenchRuntime::new(temp_db_path("browse"), TerminalManager::new())
            .with_browse_roots(vec![root.path().to_path_buf()]);

        let listing = browse_authority_directories(&runtime, None, false).unwrap();
        assert_eq!(listing.path, canonical_root.to_string_lossy());
        assert_eq!(listing.roots, vec![canonical_root.to_string_lossy()]);
        assert!(
            listing.parent.is_none(),
            "the first browse root is the top of the boundary"
        );
        let names: Vec<&str> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["Alpha", "projects"]);

        let nested =
            browse_authority_directories(&runtime, Some(&projects.to_string_lossy()), false)
                .unwrap();
        assert_eq!(
            nested.path,
            projects.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(
            nested.parent.as_deref(),
            Some(canonical_root.to_string_lossy().as_ref())
        );
        assert_eq!(nested.entries.len(), 1);
        assert_eq!(nested.entries[0].name, "vibex");
        assert_eq!(
            nested.entries[0].path,
            projects
                .join("vibex")
                .canonicalize()
                .unwrap()
                .to_string_lossy()
        );
    }

    /// The boundary is a property of the authority, not of the request: a
    /// paired device cannot talk its way out of the configured roots, and the
    /// rejection never names a path it was not allowed to see.
    #[test]
    fn authority_directory_browse_refuses_paths_outside_its_roots() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("notes.txt"), "not a directory").unwrap();
        let runtime =
            RemoteWorkbenchRuntime::new(temp_db_path("browse-bound"), TerminalManager::new())
                .with_browse_roots(vec![root.path().to_path_buf()]);

        let escaped =
            browse_authority_directories(&runtime, Some(&outside.path().to_string_lossy()), false)
                .unwrap_err();
        assert_eq!(escaped.code, "remote_directory_outside_roots");
        assert!(
            !escaped
                .message
                .contains(&outside.path().to_string_lossy().to_string()),
            "the rejection must not echo an out-of-root path"
        );

        let missing = browse_authority_directories(
            &runtime,
            Some("/vibex-browse-missing-root-sentinel"),
            false,
        )
        .unwrap_err();
        assert_eq!(missing.code, "remote_directory_unavailable");

        let file = browse_authority_directories(
            &runtime,
            Some(&root.path().join("notes.txt").to_string_lossy()),
            false,
        )
        .unwrap_err();
        assert_eq!(file.code, "remote_directory_not_directory");
    }

    /// A device with full control browses the whole host, not just the roots.
    ///
    /// It can already open a terminal and run anything, so fencing its picker
    /// to the browse roots protects nothing and leaves the reader unable to
    /// open a project outside them. The filesystem root becomes its boundary:
    /// "up" stops at `/`, and the configured roots are still offered as
    /// shortcuts.
    #[test]
    fn a_full_control_device_browses_the_whole_filesystem() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("projects")).unwrap();
        let runtime =
            RemoteWorkbenchRuntime::new(temp_db_path("browse-full"), TerminalManager::new())
                .with_browse_roots(vec![root.path().to_path_buf()]);

        // A directory outside the configured roots now lists, and is its own
        // starting point rather than a refusal.
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(outside.path().join("elsewhere")).unwrap();
        let listing =
            browse_authority_directories(&runtime, Some(&outside.path().to_string_lossy()), true)
                .unwrap();
        assert_eq!(
            listing.path,
            outside.path().canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "elsewhere");
        // The configured roots stay as shortcuts, so the picker can still offer
        // the host's usual starting places.
        assert_eq!(
            listing.roots,
            vec![root.path().canonicalize().unwrap().to_string_lossy()]
        );

        // The filesystem root is the top: the climb stops there instead of at
        // the configured root.
        let canonical_outside = outside.path().canonicalize().unwrap();
        let fs_root = canonical_outside
            .ancestors()
            .last()
            .expect("canonical path has a filesystem root")
            .to_path_buf();
        let expected_top_entry = canonical_outside
            .components()
            .find_map(|component| match component {
                std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .expect("canonical temp dir sits under a top-level directory");
        let top =
            browse_authority_directories(&runtime, Some(&fs_root.to_string_lossy()), true).unwrap();
        assert_eq!(top.path, fs_root.to_string_lossy());
        assert!(
            top.parent.is_none(),
            "the filesystem root is the top of a full-control browse"
        );
        assert!(
            top.entries
                .iter()
                .any(|entry| entry.name.eq_ignore_ascii_case(&expected_top_entry)),
            "the whole filesystem is listed, not the configured roots"
        );
    }

    /// A symlinked directory is visible from inside the root, but following it
    /// re-runs the boundary check against the resolved target.
    #[cfg(unix)]
    #[test]
    fn authority_directory_browse_refuses_a_symlink_out_of_its_roots() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        let runtime =
            RemoteWorkbenchRuntime::new(temp_db_path("browse-link"), TerminalManager::new())
                .with_browse_roots(vec![root.path().to_path_buf()]);

        let listing = browse_authority_directories(&runtime, None, false).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "escape");
        assert!(
            Path::new(&listing.entries[0].path).starts_with(root.path().canonicalize().unwrap()),
            "the listing keeps the in-root path so following it is re-checked"
        );

        let escaped = browse_authority_directories(&runtime, Some(&listing.entries[0].path), false)
            .unwrap_err();
        assert_eq!(escaped.code, "remote_directory_outside_roots");
    }

    /// Without an explicit contract the runtime home stays the only browsable
    /// path, which is also the only path the documented container deployment
    /// persists.
    #[test]
    fn authority_directory_browse_defaults_to_the_runtime_home() {
        let db_path = temp_db_path("browse-default");
        let runtime = RemoteWorkbenchRuntime::new(db_path.clone(), TerminalManager::new());
        assert_eq!(
            runtime.browse_roots(),
            [db_path.parent().unwrap().to_path_buf()]
        );
        assert_eq!(
            runtime.clone().with_browse_roots(Vec::new()).browse_roots(),
            [db_path.parent().unwrap().to_path_buf()]
        );
    }

    fn temp_db_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-remote-{label}-{}.db",
            RequestId::new().as_str()
        ))
    }

    fn temp_workspace_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-remote-workspace-{label}-{}",
            RequestId::new().as_str()
        ))
    }

    fn ensure_workspace(db_path: &Path, workspace_root: &Path) -> vibex_core::WorkspaceRecord {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        WorkspaceRepository::ensure(&conn, workspace_root, WorkspaceMode::CurrentCheckout)
            .unwrap()
            .1
    }

    fn cleanup_db(path: PathBuf) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    fn cleanup_workspace(path: PathBuf) {
        let _ = std::fs::remove_dir_all(path);
    }

    async fn spawn_ws_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = build_default_disabled_router();

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        format!("ws://{addr}/ws")
    }

    async fn spawn_ws_agent_server(manager: Arc<AgentManager>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager);

        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });

        format!("ws://{addr}/ws")
    }
    /// Composer discovery must resolve on the authority: the client only knows
    /// the trigger and the query.
    #[tokio::test]
    async fn composer_command_discovery_runs_on_the_authority() {
        struct TestComposerSource {
            requests: Mutex<Vec<String>>,
        }

        #[async_trait::async_trait]
        impl RemoteAgentCommandDiscoverySource for TestComposerSource {
            async fn discover_commands(
                &self,
                request: vibex_core::AgentCommandDiscoverRequest,
            ) -> VibexResult<vibex_core::AgentCommandDiscovery> {
                self.requests
                    .lock()
                    .map_err(|_| {
                        VibexError::process("test_lock_poisoned", "test lock is poisoned")
                    })?
                    .push(request.query.clone().unwrap_or_default());
                Ok(vibex_core::AgentCommandDiscovery {
                    response: vibex_core::AgentCommandDiscoverResponse {
                        entries: Vec::new(),
                        diagnostics: Vec::new(),
                    },
                    slash_commands: true,
                    skills: false,
                    quick_phrases: Vec::new(),
                    delegation_entries: Vec::new(),
                    session_entries: Vec::new(),
                })
            }
        }

        let (db_path, manager) = test_agent_manager("composer-discovery");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let source = Arc::new(TestComposerSource {
            requests: Mutex::new(Vec::new()),
        });
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_composer_command_source(source.clone());
        let router = build_router_with_dispatcher(dispatcher);

        let discovered = post_agent(
            router.clone(),
            RemoteAgentRequest::DiscoverCommands(vibex_core::RemoteAgentDiscoverCommandsRequest {
                auth: reader,
                request: vibex_core::AgentCommandDiscoverRequest {
                    agent_id: None,
                    provider_profile_id: None,
                    session_id: None,
                    workspace_id: None,
                    trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                    query: Some("/pl".to_string()),
                    limit: Some(5),
                },
            }),
        )
        .await;
        let payload: vibex_core::RemoteAgentDiscoverCommandsResponse =
            serde_json::from_value(discovered.payload.unwrap()).unwrap();
        assert!(payload.discovery.slash_commands);
        assert!(!payload.discovery.skills);
        assert_eq!(*source.requests.lock().unwrap(), vec!["/pl".to_string()]);

        // A service without the source must say so instead of answering an
        // empty catalogue that looks like "no commands".
        let bare = build_router_with_dispatcher(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        let unavailable = post_agent(
            bare,
            RemoteAgentRequest::DiscoverCommands(vibex_core::RemoteAgentDiscoverCommandsRequest {
                auth: pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader2"),
                request: vibex_core::AgentCommandDiscoverRequest {
                    agent_id: None,
                    provider_profile_id: None,
                    session_id: None,
                    workspace_id: None,
                    trigger: Some(vibex_core::AgentCommandTrigger::Slash),
                    query: None,
                    limit: None,
                },
            }),
        )
        .await;
        assert!(unavailable.payload.is_none());
    }

    #[test]
    fn open_migrated_database_caches_verified_file_and_remigrates_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("remote-cache-test.db");

        let conn = open_migrated_database(&db_path).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(count > 0);
        drop(conn);

        // Subsequent open on the same file hits the verified cache.
        let key = VerifiedSchemaKey::for_path(&db_path);
        assert!(verified_schema_keys().lock().unwrap().contains(&key));
        let conn = open_migrated_database(&db_path).unwrap();
        let second_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(second_count, count);
        drop(conn);

        // Replacing the file at the same path creates a fresh database that
        // must still be migrated instead of assuming the previous inode's state.
        #[cfg(unix)]
        {
            std::fs::remove_file(&db_path).unwrap();
            let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
            let _ = std::fs::remove_file(db_path.with_extension("db-shm"));
            // Keep a dummy file to avoid immediate inode reuse on tmpfs/ext4.
            let _hold = std::fs::File::create(dir.path().join("inode-spacer")).unwrap();
            let conn = open_migrated_database(&db_path).unwrap();
            let fresh_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(fresh_count, count);
        }
    }

    #[tokio::test]
    async fn remote_agent_subscription_quota_routes_through_usage_source() {
        struct TestUsageSource {
            single_calls: Mutex<Vec<(String, bool)>>,
            list_calls: Mutex<Vec<bool>>,
        }

        #[async_trait]
        impl RemoteAgentUsageSource for TestUsageSource {
            async fn session_token_usage(
                &self,
                _session_id: &vibex_core::VibexSessionId,
            ) -> VibexResult<Option<vibex_core::AgentTokenUsage>> {
                Ok(None)
            }

            async fn usage_statistics(
                &self,
                _request: vibex_core::AgentUsageStatisticsRequest,
            ) -> VibexResult<vibex_core::AgentUsageStatistics> {
                Err(VibexError::validation(
                    "not_needed",
                    "not exercised by quota test",
                ))
            }

            async fn agent_subscription_quota(
                &self,
                agent_id: &vibex_core::AgentId,
                force_refresh: bool,
            ) -> VibexResult<vibex_core::AgentSubscriptionQuota> {
                self.single_calls
                    .lock()
                    .unwrap()
                    .push((agent_id.as_str().to_string(), force_refresh));
                Ok(vibex_core::AgentSubscriptionQuota {
                    agent_id: agent_id.clone(),
                    agent_label: "Codex".to_string(),
                    status: vibex_core::AgentQuotaStatus::Available,
                    source: "codex-app-server".to_string(),
                    account_label: Some("remote@example.com".to_string()),
                    plan_label: Some("Pro".to_string()),
                    auth_mode: Some("ChatGPT".to_string()),
                    windows: Vec::new(),
                    balances: Vec::new(),
                    details: Vec::new(),
                    note: None,
                    fetched_at_ms: 1_700_000_000_000,
                })
            }

            async fn list_agent_subscription_quotas(
                &self,
                force_refresh: bool,
            ) -> VibexResult<vibex_core::AgentSubscriptionQuotaList> {
                self.list_calls.lock().unwrap().push(force_refresh);
                let quota = self
                    .agent_subscription_quota(
                        &vibex_core::AgentId::parse("codex").unwrap(),
                        force_refresh,
                    )
                    .await?;
                Ok(vibex_core::AgentSubscriptionQuotaList {
                    items: vec![quota],
                    fetched_at_ms: 1_700_000_000_000,
                })
            }
        }

        let (db_path, manager) = test_agent_manager("subscription-quota");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let source = Arc::new(TestUsageSource {
            single_calls: Mutex::new(Vec::new()),
            list_calls: Mutex::new(Vec::new()),
        });
        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager)
                .with_agent_usage_source(source.clone());
        let router = build_router_with_dispatcher(dispatcher);

        let single = post_agent(
            router.clone(),
            RemoteAgentRequest::GetSubscriptionQuota(
                vibex_core::RemoteAgentSubscriptionQuotaRequest {
                    auth: reader.clone(),
                    agent_id: vibex_core::AgentId::parse("codex").unwrap(),
                    force_refresh: true,
                },
            ),
        )
        .await;
        let single_payload: RemoteAgentSubscriptionQuotaResponse =
            serde_json::from_value(single.payload.unwrap()).unwrap();
        assert_eq!(single_payload.quota.agent_id.as_str(), "codex");
        assert_eq!(
            single_payload.quota.account_label.as_deref(),
            Some("remote@example.com")
        );

        let listed = post_agent(
            router,
            RemoteAgentRequest::ListSubscriptionQuotas(
                vibex_core::RemoteAgentSubscriptionQuotaListRequest {
                    auth: reader,
                    force_refresh: false,
                },
            ),
        )
        .await;
        let list_payload: RemoteAgentSubscriptionQuotaListResponse =
            serde_json::from_value(listed.payload.unwrap()).unwrap();
        assert_eq!(list_payload.list.items.len(), 1);
        assert_eq!(list_payload.list.items[0].agent_id.as_str(), "codex");
        assert_eq!(
            *source.single_calls.lock().unwrap(),
            vec![("codex".to_string(), true), ("codex".to_string(), false)]
        );
        assert_eq!(*source.list_calls.lock().unwrap(), vec![false]);

        // Without a usage source installed, the gateway reports unavailability.
        let bare = build_router_with_dispatcher(RemoteDispatcher::new(
            RemoteServiceConfig::loopback_disabled(),
        ));
        let unavailable = post_agent(
            bare,
            RemoteAgentRequest::ListSubscriptionQuotas(
                vibex_core::RemoteAgentSubscriptionQuotaListRequest {
                    auth: pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader2"),
                    force_refresh: false,
                },
            ),
        )
        .await;
        assert!(unavailable.payload.is_none());
    }

    #[tokio::test]
    async fn remote_fetch_timeline_and_item_inline_host_local_image_attachments() {
        use base64::Engine as _;

        let (db_path, manager) = test_agent_manager("host-local-images");
        let reader = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let session = create_mock_session(&manager, "host-local-images").await;

        let dir = tempfile::tempdir().unwrap();
        let png_bytes = vec![137_u8, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3, 4];
        let image_path = dir.path().join("粘贴的图片 1.png");
        std::fs::write(&image_path, &png_bytes).unwrap();
        let missing_path = dir.path().join("deleted.png");
        let text_file_path = dir.path().join("notes.rs");
        std::fs::write(&text_file_path, b"fn main() {}").unwrap();

        let item = {
            let mut conn = open_database(manager.database_path()).unwrap();
            TimelineRepository::append(
                &mut conn,
                &session.id,
                vibex_core::TimelineSource::User,
                vibex_core::TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "look at these".into(),
                    attachments: vec![
                        vibex_core::MessageAttachment {
                            label: "粘贴的图片.png".into(),
                            mime_type: None,
                            uri: Some(format!("file://{}", image_path.to_string_lossy())),
                            inline_text_offset: Some(0),
                        },
                        vibex_core::MessageAttachment {
                            label: "notes.rs".into(),
                            mime_type: Some("text/plain".into()),
                            uri: Some(format!("file://{}", text_file_path.to_string_lossy())),
                            inline_text_offset: None,
                        },
                        vibex_core::MessageAttachment {
                            label: "deleted.png".into(),
                            mime_type: Some("image/png".into()),
                            uri: Some(format!("file://{}", missing_path.to_string_lossy())),
                            inline_text_offset: None,
                        },
                    ],
                    ..Default::default()
                }),
                None,
                None,
                vibex_core::TimelineRedactionState::None,
            )
            .unwrap()
        };

        let dispatcher =
            RemoteDispatcher::with_agent_manager(RemoteServiceConfig::loopback_disabled(), manager);
        let router = build_router_with_dispatcher(dispatcher);

        // 1. FetchTimeline returns summary markers for host-local images while keeping
        //    non-image file URIs untouched.
        let page_envelope = post_agent(
            router.clone(),
            RemoteAgentRequest::FetchTimeline(vibex_core::RemoteAgentTimelineFetchRequest {
                auth: reader.clone(),
                request: FetchTimelineRequest {
                    session_id: session.id.clone(),
                    after_sequence: None,
                    before_sequence: None,
                    limit: 50,
                    max_turns: None,
                    max_bytes: None,
                },
            }),
        )
        .await;
        let page_response: RemoteAgentTimelineFetchResponse =
            serde_json::from_value(page_envelope.payload.unwrap()).unwrap();
        assert_eq!(page_response.page.items.len(), 1);
        let summary_item = &page_response.page.items[0];
        assert_eq!(
            summary_item.payload_depth,
            vibex_core::TimelinePayloadDepth::Summary
        );
        let vibex_core::TimelinePayload::UserMessage(summary_msg) = &summary_item.payload else {
            panic!("expected UserMessage summary");
        };
        assert_eq!(
            summary_msg.attachments[0].uri.as_deref(),
            Some("vibex-inline-attachment://0")
        );
        assert_eq!(
            summary_msg.attachments[0].mime_type.as_deref(),
            Some("image/png")
        );
        assert_eq!(
            summary_msg.attachments[1].uri.as_deref(),
            Some(format!("file://{}", text_file_path.to_string_lossy()).as_str())
        );
        assert_eq!(
            summary_msg.attachments[2].uri.as_deref(),
            Some("vibex-inline-attachment://2")
        );

        // 2. FetchTimelineItem reads the host-local image into a data: URL,
        //    preserves non-image files, and gracefully skips missing files.
        let detail_envelope = post_agent(
            router,
            RemoteAgentRequest::FetchTimelineItem(
                vibex_core::RemoteAgentTimelineItemFetchRequest {
                    auth: reader,
                    request: vibex_core::FetchTimelineItemRequest {
                        session_id: session.id.clone(),
                        sequence: item.sequence,
                        include_full_detail: false,
                    },
                },
            ),
        )
        .await;
        let detail_response: RemoteAgentTimelineItemFetchResponse =
            serde_json::from_value(detail_envelope.payload.unwrap()).unwrap();
        let expected_data_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png_bytes)
        );
        let vibex_core::TimelinePayload::UserMessage(detail_msg) = &detail_response.item.payload
        else {
            panic!("expected UserMessage detail");
        };
        assert_eq!(
            detail_msg.attachments[0].uri.as_deref(),
            Some(expected_data_uri.as_str())
        );
        assert_eq!(
            detail_msg.attachments[0].mime_type.as_deref(),
            Some("image/png")
        );
        assert_eq!(
            detail_msg.attachments[1].uri.as_deref(),
            Some(format!("file://{}", text_file_path.to_string_lossy()).as_str())
        );
        assert_eq!(
            detail_msg.attachments[2].uri.as_deref(),
            Some(format!("file://{}", missing_path.to_string_lossy()).as_str())
        );

        // 3. Live UserMessage events also rewrite host-local images to summary markers
        //    so remote subscribers hydrate them instead of reading local disk paths.
        let live_envelope = remote_timeline_event(TimelineLiveEvent {
            session_id: session.id.clone(),
            sequence: item.sequence,
            item,
        })
        .unwrap();
        let live_event: TimelineLiveEvent =
            serde_json::from_value(live_envelope.payload.unwrap()).unwrap();
        assert_eq!(
            live_event.item.payload_depth,
            vibex_core::TimelinePayloadDepth::Summary
        );
        let vibex_core::TimelinePayload::UserMessage(live_msg) = &live_event.item.payload else {
            panic!("expected UserMessage live event");
        };
        assert_eq!(
            live_msg.attachments[0].uri.as_deref(),
            Some("vibex-inline-attachment://0")
        );
    }

    /// Appends `count` final Agent messages of about `bytes` bytes each.
    fn append_sized_timeline(
        manager: &AgentManager,
        session: &AgentSession,
        count: usize,
        bytes: usize,
    ) {
        let mut conn = open_database(manager.database_path()).unwrap();
        for index in 0..count {
            TimelineRepository::append(
                &mut conn,
                &session.id,
                vibex_core::TimelineSource::Agent,
                vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: format!("{index:04}{}", "x".repeat(bytes)),
                    is_final: true,
                }),
                None,
                None,
                vibex_core::TimelineRedactionState::None,
            )
            .unwrap();
        }
    }

    fn timeline_cursor(session: &AgentSession, after_sequence: i64) -> RemoteAgentTimelineCursor {
        RemoteAgentTimelineCursor {
            session_id: session.id.clone(),
            after_sequence,
        }
    }

    fn caught_up_sequences(response: &RemoteAgentCatchUpResponse) -> Vec<(String, i64)> {
        response
            .events
            .iter()
            .map(|envelope| {
                let event: TimelineLiveEvent =
                    serde_json::from_value(envelope.payload.clone().unwrap()).unwrap();
                (event.session_id.as_str().to_owned(), event.sequence)
            })
            .collect()
    }

    /// One byte budget covers every cursor of a `CatchUp`. A cursor the budget
    /// did not reach comes back unchanged, `has_more` says so, and reading on
    /// from `next_cursors` returns each item exactly once.
    #[tokio::test]
    async fn catch_up_spends_one_byte_budget_across_cursors_and_continues() {
        let (db_path, manager) = test_agent_manager("catch-up-budget");
        let first = create_mock_session(&manager, "catch-up-budget-a").await;
        let second = create_mock_session(&manager, "catch-up-budget-b").await;
        append_sized_timeline(&manager, &first, 6, 40 * 1024);
        append_sized_timeline(&manager, &second, 6, 40 * 1024);
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let budget = 100 * 1024;

        let mut cursors = vec![timeline_cursor(&first, 0), timeline_cursor(&second, 0)];
        let mut seen = Vec::new();
        let mut rounds = 0;
        loop {
            rounds += 1;
            assert!(rounds < 20, "catch-up never finished");
            let response = catch_up_agent_timeline(
                &manager,
                RemoteAgentCatchUpRequest {
                    auth: auth.clone(),
                    cursors: cursors.clone(),
                    limit: Some(500),
                    max_bytes: Some(budget),
                },
            )
            .await
            .unwrap();
            let page = caught_up_sequences(&response);
            assert!(!page.is_empty(), "every round makes progress");
            // At most one item past the budget: the "one item" rule.
            assert!(page.len() <= 3, "{page:?}");
            if rounds == 1 {
                assert!(page.iter().all(|(id, _)| id == first.id.as_str()));
                assert_eq!(response.next_cursors[1], cursors[1], "untouched cursor");
            }
            seen.extend(page);
            cursors = response.next_cursors.clone();
            if response.has_more == Some(false) {
                break;
            }
            assert_eq!(response.has_more, Some(true));
        }
        let expected = [&first, &second]
            .iter()
            .flat_map(|session| (1..=6).map(|sequence| (session.id.as_str().to_owned(), sequence)))
            .collect::<Vec<_>>();
        assert_eq!(seen, expected);

        // A budget above one page is clamped to one page.
        let response = catch_up_agent_timeline(
            &manager,
            RemoteAgentCatchUpRequest {
                auth,
                cursors: vec![timeline_cursor(&first, 0), timeline_cursor(&second, 0)],
                limit: Some(500),
                max_bytes: Some(u32::MAX),
            },
        )
        .await
        .unwrap();
        assert!(caught_up_sequences(&response).len() <= 7);
        assert_eq!(response.has_more, Some(true));

        cleanup_db(db_path);
    }

    /// A resubscription's replay answers a position it can serve whole and
    /// refuses one it cannot: past the stored end, an unknown session, or a
    /// backlog larger than the replay budget.
    #[tokio::test]
    async fn replay_answers_positions_in_range_and_refuses_the_rest() {
        let (db_path, manager) = test_agent_manager("replay-range");
        let small = create_mock_session(&manager, "replay-range-small").await;
        let large = create_mock_session(&manager, "replay-range-large").await;
        append_sized_timeline(&manager, &small, 5, 64);
        append_sized_timeline(&manager, &large, 8, 40 * 1024);

        let replay = replay_agent_timelines(&manager, &[timeline_cursor(&small, 2)]).await;
        assert!(!replay.out_of_range);
        assert_eq!(
            replay
                .events
                .iter()
                .map(|event| event.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4, 5]
        );

        let current = replay_agent_timelines(&manager, &[timeline_cursor(&small, 5)]).await;
        assert!(!current.out_of_range && current.events.is_empty());

        let past_end = replay_agent_timelines(&manager, &[timeline_cursor(&small, 99)]).await;
        assert!(past_end.out_of_range && past_end.events.is_empty());

        let too_large = replay_agent_timelines(&manager, &[timeline_cursor(&large, 0)]).await;
        assert!(too_large.out_of_range && too_large.events.is_empty());
        // The tail of the same session fits.
        let tail = replay_agent_timelines(&manager, &[timeline_cursor(&large, 6)]).await;
        assert!(!tail.out_of_range);
        assert_eq!(tail.events.len(), 2);

        let unknown = replay_agent_timelines(
            &manager,
            &[RemoteAgentTimelineCursor {
                session_id: vibex_core::VibexSessionId::new(),
                after_sequence: 3,
            }],
        )
        .await;
        assert!(unknown.out_of_range);

        // A session that fits is still replayed next to one that does not.
        let mixed = replay_agent_timelines(
            &manager,
            &[timeline_cursor(&large, 0), timeline_cursor(&small, 4)],
        )
        .await;
        assert!(mixed.out_of_range);
        assert_eq!(mixed.events.len(), 1);

        cleanup_db(db_path);
    }

    /// The item cap covers the whole replay, not each session, and one item
    /// larger than the byte budget is refused rather than sent alone.
    #[tokio::test]
    async fn replay_caps_items_across_sessions_and_refuses_an_oversized_item() {
        let (db_path, manager) = test_agent_manager("replay-caps");
        let first = create_mock_session(&manager, "replay-caps-first").await;
        let second = create_mock_session(&manager, "replay-caps-second").await;
        let huge = create_mock_session(&manager, "replay-caps-huge").await;
        append_sized_timeline(&manager, &first, 100, 16);
        append_sized_timeline(&manager, &second, 100, 16);
        append_sized_timeline(&manager, &huge, 1, 300 * 1024);
        // One session's 100 rows fit the total cap; both sessions' 200 do not.
        const { assert!(100 < vibex_core::REMOTE_REPLAY_MAX_ITEMS) };
        const { assert!(200 > vibex_core::REMOTE_REPLAY_MAX_ITEMS) };

        let both = replay_agent_timelines(
            &manager,
            &[timeline_cursor(&first, 0), timeline_cursor(&second, 0)],
        )
        .await;
        assert!(both.out_of_range);
        assert_eq!(both.events.len(), 100);
        assert!(both.events.iter().all(|event| event.session_id == first.id));

        let oversized = replay_agent_timelines(&manager, &[timeline_cursor(&huge, 0)]).await;
        assert!(oversized.out_of_range && oversized.events.is_empty());

        cleanup_db(db_path);
    }

    /// `ListSessions` previews share one budget; sessions past it get the
    /// omitted preview a `timeline_limit` of 0 asks for.
    #[tokio::test]
    async fn session_list_previews_share_one_byte_budget() {
        let (db_path, manager) = test_agent_manager("preview-budget");
        for index in 0..6 {
            let session = create_mock_session(&manager, &format!("preview-budget-{index}")).await;
            append_sized_timeline(&manager, &session, 1, 300 * 1024);
        }
        let auth = pair_device(&db_path, RemoteDevicePermissionLevel::ReadOnly, "Reader");
        let router = build_router_with_agent(RemoteServiceConfig::loopback_disabled(), manager);
        let response = post_agent(
            router,
            RemoteAgentRequest::ListSessions(RemoteAgentSessionListRequest {
                auth,
                include_archived: Some(false),
                timeline_limit: Some(50),
            }),
        )
        .await;
        let list: RemoteAgentSessionListResponse =
            serde_json::from_value(response.payload.unwrap()).unwrap();
        assert_eq!(list.sessions.len(), 6);
        let previewed = list
            .sessions
            .iter()
            .filter(|summary| !summary.latest_timeline.items.is_empty())
            .count();
        // 300 KiB each against 1 MiB: three fit, the fourth spends the rest.
        assert_eq!(previewed, 4);

        cleanup_db(db_path);
    }

    #[test]
    fn a_terminal_snapshot_keeps_only_its_newest_output() {
        let terminal_id = TerminalId::new();
        let chunk = |sequence: i64, bytes: usize| vibex_core::TerminalOutputChunk {
            terminal_id: terminal_id.clone(),
            sequence,
            data: "x".repeat(bytes),
            timestamp_ms: 0,
        };
        let mut chunks = (1..=10).map(|sequence| chunk(sequence, 300)).collect();
        keep_newest_terminal_output(&mut chunks, 1_000);
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.sequence)
                .collect::<Vec<_>>(),
            vec![8, 9, 10]
        );
        // One chunk larger than the budget is still sent.
        let mut huge = vec![chunk(1, 10), chunk(2, 5_000)];
        keep_newest_terminal_output(&mut huge, 1_000);
        assert_eq!(huge.len(), 1);
        assert_eq!(huge[0].sequence, 2);
        let mut empty = Vec::new();
        keep_newest_terminal_output(&mut empty, 1_000);
        assert!(empty.is_empty());
    }

    #[test]
    fn a_remote_file_read_is_clamped_to_the_editor_limit() {
        assert_eq!(remote_file_read_bytes(None), 1024 * 1024);
        assert_eq!(remote_file_read_bytes(Some(512)), 512);
        assert_eq!(
            remote_file_read_bytes(Some(u64::MAX)),
            REMOTE_FILE_READ_MAX_BYTES
        );
    }

    #[tokio::test]
    async fn plugin_rpc_enforces_provider_settings_auth_forbids_local_paths_and_notifies_observer()
    {
        struct ObserverSpy {
            events: Arc<std::sync::Mutex<Vec<vibex_core::RemotePluginChangedEvent>>>,
        }

        impl RemotePluginChangeObserver for ObserverSpy {
            fn on_plugin_changed(&self, event: vibex_core::RemotePluginChangedEvent) {
                self.events.lock().unwrap().push(event);
            }
        }

        let (db_path, manager) = test_agent_manager("remote-plugin-auth");
        let home_dir = db_path
            .parent()
            .expect("db parent")
            .join("plugin-auth-home");
        std::fs::create_dir_all(&home_dir).expect("home_dir");

        // Install a local plugin on the authority so we can test remote mutations + observer.
        let svc = vibex_config_switch::PluginConfigService::new(&home_dir, &db_path);
        let scaffold = svc
            .scaffold_plugin(vibex_config_switch::PluginScaffoldRequest {
                template: vibex_config_switch::PluginStarterTemplate::NativeUi,
                slug: "auth-check-plugin".to_owned(),
                name: "Auth Check Plugin".to_owned(),
                publisher: Some("local".to_owned()),
                description: None,
                target_parent_dir: Some(home_dir.to_string_lossy().into_owned()),
            })
            .expect("scaffold");
        let attached = svc
            .attach_local_plugin(vibex_core::PluginLocalAttachRequest {
                directory: scaffold.directory.clone(),
                created_by_session_id: None,
                approved_permissions: vec!["storage".to_owned()],
            })
            .expect("attach locally");
        let plugin_id = attached.plugin_id.clone();

        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let dispatcher = RemoteDispatcher::with_agent_manager(
            RemoteServiceConfig::loopback_disabled(),
            manager.clone(),
        )
        .with_plugin_home_dir(home_dir.clone())
        .with_plugin_change_observer(Arc::new(ObserverSpy {
            events: observed.clone(),
        }));
        let router = build_router_with_dispatcher(dispatcher);

        // 1. PeerInstance (even with FullControl) MUST be denied both reads and writes.
        let peer_auth = {
            let conn = open_migrated_database(&db_path).unwrap();
            let code = RemoteTrustService::create_peer_instance_pairing_code(
                &conn,
                RemoteDevicePermissionLevel::FullControl,
                Some(60_000),
            )
            .unwrap();
            let claimed = RemoteTrustService::claim_peer_instance_pairing_code(
                &conn,
                RemoteClaimPairingCodeRequest {
                    pairing_code: code.pairing_code,
                    display_name: "peer-plugin-test".to_string(),
                    public_key: Some("peer-key-plugin".to_string()),
                },
            )
            .unwrap();
            RemoteAuthProof {
                device_id: claimed.device.device_id,
                auth_token: claimed.auth_token,
            }
        };
        let peer_list = post_agent(
            router.clone(),
            RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                auth: peer_auth.clone(),
                request: vibex_core::RemotePluginAction::ListInstalled,
            }),
        )
        .await;
        assert_eq!(peer_list.status, RemoteEnvelopeStatus::Error);
        assert_eq!(
            peer_list.error.as_ref().map(|e| e.code.as_str()),
            Some("remote_permission_denied"),
            "PeerInstance must not read host plugins"
        );
        let peer_mutate = post_agent(
            router.clone(),
            RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                auth: peer_auth,
                request: vibex_core::RemotePluginAction::SetEnabled {
                    request: vibex_core::PluginSetEnabledRequest {
                        plugin_id: plugin_id.clone(),
                        enabled: false,
                    },
                    idempotency_key: None,
                },
            }),
        )
        .await;
        assert_eq!(peer_mutate.status, RemoteEnvelopeStatus::Error);
        assert_eq!(
            peer_mutate.error.as_ref().map(|e| e.code.as_str()),
            Some("remote_permission_denied"),
            "PeerInstance must not mutate host plugins"
        );

        // 2. ReadOnly & ApproveOnly Clients may read plugins, but are denied mutations
        //    including CheckLocal and CheckUpdates.
        for level in [
            RemoteDevicePermissionLevel::ReadOnly,
            RemoteDevicePermissionLevel::ApproveOnly,
        ] {
            let client_auth = pair_device(&db_path, level, "LimitedClient");
            let list_resp = post_agent(
                router.clone(),
                RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                    auth: client_auth.clone(),
                    request: vibex_core::RemotePluginAction::ListInstalled,
                }),
            )
            .await;
            assert_eq!(list_resp.status, RemoteEnvelopeStatus::Ok);

            for denied_action in [
                vibex_core::RemotePluginAction::CheckLocal {
                    request: vibex_core::PluginLocalCheckRequest {
                        directory: scaffold.directory.clone(),
                    },
                },
                vibex_core::RemotePluginAction::CheckUpdates,
                vibex_core::RemotePluginAction::SetEnabled {
                    request: vibex_core::PluginSetEnabledRequest {
                        plugin_id: plugin_id.clone(),
                        enabled: false,
                    },
                    idempotency_key: None,
                },
            ] {
                let resp = post_agent(
                    router.clone(),
                    RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                        auth: client_auth.clone(),
                        request: denied_action,
                    }),
                )
                .await;
                assert_eq!(resp.status, RemoteEnvelopeStatus::Error);
                assert_eq!(
                    resp.error.as_ref().map(|e| e.code.as_str()),
                    Some("remote_permission_denied")
                );
            }
        }

        // 3. FullControl Client is STILL forbidden from probing/attaching host local paths,
        //    while legitimate mutations succeed and notify the change observer.
        let full_auth = pair_device(
            &db_path,
            RemoteDevicePermissionLevel::FullControl,
            "OwnerClient",
        );
        for local_action in [
            vibex_core::RemotePluginAction::CheckLocal {
                request: vibex_core::PluginLocalCheckRequest {
                    directory: scaffold.directory.clone(),
                },
            },
            vibex_core::RemotePluginAction::AttachLocal {
                request: vibex_core::PluginLocalAttachRequest {
                    directory: scaffold.directory.clone(),
                    created_by_session_id: None,
                    approved_permissions: Vec::new(),
                },
                idempotency_key: None,
            },
            vibex_core::RemotePluginAction::Install {
                request: vibex_core::PluginInstallRequest {
                    plugin_id: None,
                    version: None,
                    source_uri: Some(scaffold.directory.clone()),
                    approved_permissions: Vec::new(),
                },
                idempotency_key: None,
            },
        ] {
            let resp = post_agent(
                router.clone(),
                RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                    auth: full_auth.clone(),
                    request: local_action,
                }),
            )
            .await;
            assert_eq!(resp.status, RemoteEnvelopeStatus::Error);
            assert_eq!(
                resp.error.as_ref().map(|e| e.code.as_str()),
                Some("remote_plugin_local_path_forbidden")
            );
        }

        // Legitimate mutation -> notifies observer with CatalogChanged.
        let disable_resp = post_agent(
            router.clone(),
            RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                auth: full_auth.clone(),
                request: vibex_core::RemotePluginAction::SetEnabled {
                    request: vibex_core::PluginSetEnabledRequest {
                        plugin_id: plugin_id.clone(),
                        enabled: false,
                    },
                    idempotency_key: None,
                },
            }),
        )
        .await;
        assert_eq!(disable_resp.status, RemoteEnvelopeStatus::Ok);

        // Legitimate settings mutation -> notifies observer with SettingsChanged { plugin_id }.
        let settings_resp = post_agent(
            router.clone(),
            RemoteAgentRequest::PluginRpc(vibex_core::RemotePluginRpcRequest {
                auth: full_auth,
                request: vibex_core::RemotePluginAction::SetSettings {
                    request: vibex_core::PluginSettingsUpdateRequest {
                        plugin_id: plugin_id.clone(),
                        values: std::collections::BTreeMap::from([(
                            "refreshSec".to_owned(),
                            serde_json::json!(15),
                        )]),
                    },
                    idempotency_key: None,
                },
            }),
        )
        .await;
        assert_eq!(settings_resp.status, RemoteEnvelopeStatus::Ok);

        let recorded = observed.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                vibex_core::RemotePluginChangedEvent::CatalogChanged,
                vibex_core::RemotePluginChangedEvent::SettingsChanged { plugin_id },
            ]
        );

        let _ = std::fs::remove_dir_all(&home_dir);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn inline_remote_timeline_item_image_attachments_enforces_single_open_budget() {
        use std::pin::Pin;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::{Context, Poll};

        struct CountingReader {
            data: Vec<u8>,
            pos: usize,
            bytes_read: Arc<AtomicUsize>,
        }

        impl tokio::io::AsyncRead for CountingReader {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> Poll<std::io::Result<()>> {
                if self.pos >= self.data.len() {
                    return Poll::Ready(Ok(()));
                }
                let remaining = self.data.len() - self.pos;
                let to_copy = remaining.min(buf.remaining());
                buf.put_slice(&self.data[self.pos..self.pos + to_copy]);
                self.pos += to_copy;
                self.bytes_read.fetch_add(to_copy, Ordering::Relaxed);
                Poll::Ready(Ok(()))
            }
        }

        // 1. Streaming read helper stops at `remaining_budget + 1` even if a
        // file grows past its initial metadata size mid-read.
        let bytes_read = Arc::new(AtomicUsize::new(0));
        let reader = CountingReader {
            data: vec![0x89; 4096],
            pos: 0,
            bytes_read: Arc::clone(&bytes_read),
        };
        assert!(
            read_bounded_async_bytes(reader, 64, 32).await.is_none(),
            "oversized stream must be rejected"
        );
        assert_eq!(
            bytes_read.load(Ordering::Relaxed),
            65,
            "stream reader must not pull more than remaining_budget + 1 bytes"
        );

        // 2. Single-open file materializer enforces remaining budget, skips
        // empty files and directories, and updates subsequent remaining budget.
        let dir = tempfile::tempdir().expect("tempdir");
        let first_path = dir.path().join("first.png");
        let too_big_path = dir.path().join("too_big.png");
        let empty_path = dir.path().join("empty.png");
        let subdir_path = dir.path().join("dir.png");
        let small_path = dir.path().join("small.png");

        std::fs::write(&first_path, vec![1u8; 40]).expect("write first");
        std::fs::write(&too_big_path, vec![2u8; 30]).expect("write too_big");
        std::fs::write(&empty_path, []).expect("write empty");
        std::fs::create_dir(&subdir_path).expect("create subdir");
        std::fs::write(&small_path, vec![3u8; 20]).expect("write small");

        let make_attachment = |path: &std::path::Path| vibex_core::MessageAttachment {
            label: path.file_name().unwrap().to_string_lossy().into_owned(),
            uri: Some(path.to_string_lossy().into_owned()),
            mime_type: Some("image/png".to_string()),
            inline_text_offset: None,
        };

        let mut item = vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: vibex_core::VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 0,
            source: vibex_core::TimelineSource::User,
            kind: vibex_core::TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: vibex_core::TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "images".to_string(),
                attachments: vec![
                    make_attachment(&first_path),
                    make_attachment(&too_big_path),
                    make_attachment(&empty_path),
                    make_attachment(&subdir_path),
                    make_attachment(&small_path),
                ],
                mentions: Vec::new(),
                provenance: vibex_core::MessageProvenance::human_input(),
                delivery: vibex_core::UserMessageDelivery::Prompt,
            }),
        };

        inline_remote_timeline_item_image_attachments_with_budget(&mut item, None, 64).await;

        let vibex_core::TimelinePayload::UserMessage(message) = &item.payload else {
            panic!("expected UserMessage payload");
        };
        assert!(
            message.attachments[0]
                .uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("data:image/png;base64,")),
            "40-byte image within 64-byte budget should be inlined"
        );
        assert_eq!(
            message.attachments[1].uri.as_deref(),
            Some(too_big_path.to_string_lossy().as_ref()),
            "30-byte image exceeding 24-byte remaining budget must be skipped"
        );
        assert_eq!(
            message.attachments[2].uri.as_deref(),
            Some(empty_path.to_string_lossy().as_ref()),
            "empty image must be skipped"
        );
        assert_eq!(
            message.attachments[3].uri.as_deref(),
            Some(subdir_path.to_string_lossy().as_ref()),
            "directory path must be skipped"
        );
        assert!(
            message.attachments[4]
                .uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("data:image/png;base64,")),
            "20-byte image within remaining 24-byte budget should be inlined"
        );
    }

    #[tokio::test]
    async fn inline_remote_tool_call_images_preserves_existing_blocks_and_falls_back_to_host_file()
    {
        use base64::Engine as _;

        let workspace = tempfile::tempdir().expect("workspace tempdir");
        let shots_dir = workspace.path().join("shots");
        std::fs::create_dir_all(&shots_dir).expect("create shots dir");
        let png_bytes = vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4, 5, 6, 7, 8];
        let relative_img_path = shots_dir.join("ui.png");
        std::fs::write(&relative_img_path, &png_bytes).expect("write png");

        let make_tool_item = |payload: vibex_core::TimelinePayload| vibex_core::TimelineItem {
            id: vibex_core::TimelineItemId::new(),
            session_id: vibex_core::VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 1_000,
            source: vibex_core::TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: vibex_core::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        };

        // 1. Existing inline image block in ToolCall.raw_extension.content_blocks is preserved.
        let preset_b64 = base64::engine::general_purpose::STANDARD.encode(b"preset-bytes");
        let mut preset_item = make_tool_item(vibex_core::TimelinePayload::ToolCall(
            vibex_core::ToolCallPayload {
                tool_call_id: "read-preset".into(),
                tool_name: "read".into(),
                status: vibex_core::ToolCallStatus::Completed,
                summary: "Read shots/ui.png".into(),
                input_summary: Some(r#"{"file_path":"shots/ui.png"}"#.into()),
                output_summary: None,
                raw_extension: Some(vibex_core::AgentEventRawExtension::new(
                    vec![
                        vibex_core::AgentEventContentBlock::image_base64(
                            "ui.png",
                            "image/png",
                            preset_b64.clone(),
                        )
                        .0,
                    ],
                    None,
                    None,
                    Vec::new(),
                    std::collections::BTreeMap::new(),
                    false,
                )),
            },
        ));
        inline_remote_timeline_item_image_attachments_with_budget(
            &mut preset_item,
            Some(&workspace.path().to_string_lossy()),
            1024,
        )
        .await;
        let vibex_core::TimelinePayload::ToolCall(preset_tool) = &preset_item.payload else {
            panic!("expected ToolCall");
        };
        let preset_blocks = &preset_tool
            .raw_extension
            .as_ref()
            .expect("raw_extension")
            .content_blocks;
        assert_eq!(preset_blocks.len(), 1);
        assert_eq!(preset_blocks[0].data.as_deref(), Some(preset_b64.as_str()));

        // 2. Host-local fallback resolves relative path against workspace_root and populates
        // base64 image block (even updating an existing summary-only "image" block in place).
        let mut fallback_item = make_tool_item(vibex_core::TimelinePayload::ToolCall(
            vibex_core::ToolCallPayload {
                tool_call_id: "read-fallback".into(),
                tool_name: "read".into(),
                status: vibex_core::ToolCallStatus::Completed,
                summary: "Read shots/ui.png".into(),
                input_summary: Some(r#"{"file_path":"shots/ui.png"}"#.into()),
                output_summary: None,
                raw_extension: Some(vibex_core::AgentEventRawExtension::new(
                    vec![vibex_core::AgentEventContentBlock::new("image", "image/png").0],
                    Some(r#"{"file_path":"shots/ui.png"}"#.into()),
                    None,
                    vec![vibex_core::AgentEventLocation::new("shots/ui.png", None, None).0],
                    std::collections::BTreeMap::new(),
                    false,
                )),
            },
        ));
        inline_remote_timeline_item_image_attachments_with_budget(
            &mut fallback_item,
            Some(&workspace.path().to_string_lossy()),
            1024,
        )
        .await;
        let vibex_core::TimelinePayload::ToolCall(fallback_tool) = &fallback_item.payload else {
            panic!("expected ToolCall");
        };
        let fallback_blocks = &fallback_tool
            .raw_extension
            .as_ref()
            .expect("raw_extension")
            .content_blocks;
        assert_eq!(fallback_blocks.len(), 1);
        assert_eq!(fallback_blocks[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(fallback_blocks[0].summary, "ui.png");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(fallback_blocks[0].data.as_deref().expect("base64 data"))
            .expect("valid base64");
        assert_eq!(decoded, png_bytes);

        // 3. Budget enforcement rejects files larger than max_inline_bytes.
        let mut over_budget = make_tool_item(vibex_core::TimelinePayload::FileOperation(
            vibex_core::FileOperationPayload {
                operation: vibex_core::FileOperationKind::Read,
                path: "shots/ui.png".into(),
                summary: "Read shots/ui.png".into(),
                old_text: None,
                new_text: None,
                patch: None,
                raw_extension: None,
            },
        ));
        inline_remote_timeline_item_image_attachments_with_budget(
            &mut over_budget,
            Some(&workspace.path().to_string_lossy()),
            png_bytes.len() as u64 - 1,
        )
        .await;
        assert!(
            over_budget.payload.raw_extension().is_none(),
            "file exceeding budget must not be inlined"
        );

        // 4. Failed ToolCall does NOT trigger host-local fallback.
        let mut failed_item = make_tool_item(vibex_core::TimelinePayload::ToolCall(
            vibex_core::ToolCallPayload {
                tool_call_id: "read-failed".into(),
                tool_name: "read".into(),
                status: vibex_core::ToolCallStatus::Failed,
                summary: "Read shots/ui.png".into(),
                input_summary: Some(r#"{"file_path":"shots/ui.png"}"#.into()),
                output_summary: Some("permission denied".into()),
                raw_extension: None,
            },
        ));
        inline_remote_timeline_item_image_attachments_with_budget(
            &mut failed_item,
            Some(&workspace.path().to_string_lossy()),
            1024,
        )
        .await;
        assert!(failed_item.payload.raw_extension().is_none());

        // 5. Symlink files are rejected by non-symlink regular-file safety checks.
        #[cfg(unix)]
        {
            let link_path = shots_dir.join("linked.png");
            std::os::unix::fs::symlink(&relative_img_path, &link_path).expect("create symlink");
            let mut symlink_item = make_tool_item(vibex_core::TimelinePayload::ToolCall(
                vibex_core::ToolCallPayload {
                    tool_call_id: "read-symlink".into(),
                    tool_name: "view_image".into(),
                    status: vibex_core::ToolCallStatus::Completed,
                    summary: "Viewed image".into(),
                    input_summary: Some(r#"{"image_path":"shots/linked.png"}"#.into()),
                    output_summary: None,
                    raw_extension: None,
                },
            ));
            inline_remote_timeline_item_image_attachments_with_budget(
                &mut symlink_item,
                Some(&workspace.path().to_string_lossy()),
                1024,
            )
            .await;
            assert!(
                symlink_item.payload.raw_extension().is_none(),
                "symlinked host image must be rejected"
            );
        }
    }

    #[test]
    fn list_browse_directories_caps_scanned_and_returned_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        for index in 0..(MAX_BROWSE_DIRECTORY_RETURN_ENTRIES + 32) {
            std::fs::create_dir(dir.path().join(format!("dir_{index:04}"))).unwrap();
        }

        let listed = list_browse_directories(dir.path()).expect("list directories");
        assert_eq!(listed.len(), MAX_BROWSE_DIRECTORY_RETURN_ENTRIES);
        assert_eq!(listed.first().map(|e| e.name.as_str()), Some("dir_0000"));
        assert_eq!(
            listed.last().map(|e| e.name.as_str()),
            Some("dir_2047"),
            "returned entries must be sorted before truncating to 2,048"
        );

        let scan_capped =
            list_browse_directories_with_limits(dir.path(), 7, 100).expect("scan-capped listing");
        assert_eq!(
            scan_capped.len(),
            7,
            "directory scan cap must stop reading entries after max_scan_entries"
        );
    }

    #[test]
    fn search_sessions_in_database_ranks_recent_matches_excludes_archived_and_caps_per_session() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("search-test.db");
        let conn = open_migrated_database(&db_path).expect("migrate search db");
        conn.execute_batch(
            "INSERT INTO projects (project_id, name, root_path, created_at_ms, updated_at_ms)
             VALUES ('project_srch', 'SearchProj', '/tmp/srch', 1, 1);
             INSERT INTO workspaces (
                workspace_id, project_id, root_path, mode, created_at_ms, updated_at_ms
             ) VALUES ('workspace_srch', 'project_srch', '/tmp/srch', 'current_checkout', 1, 1);
             INSERT INTO agent_sessions (
                session_id, title, project_id, workspace_id, workspace_root, workspace_mode,
                state, permission_mode, ask_on_risk, bypass_all_permissions,
                created_at_ms, updated_at_ms, archived_at_ms, deleted_at_ms
             ) VALUES
             ('session_recent', 'Recent SSH', 'project_srch', 'workspace_srch', '/tmp/srch',
              'current_checkout', 'idle', 'workspace_write', 1, 0, 100, 2000, NULL, NULL),
             ('session_older', 'Older SSH', 'project_srch', 'workspace_srch', '/tmp/srch',
              'current_checkout', 'idle', 'workspace_write', 1, 0, 100, 1000, NULL, NULL),
             ('session_archived', 'Archived SSH', 'project_srch', 'workspace_srch', '/tmp/srch',
              'current_checkout', 'archived', 'workspace_write', 1, 0, 100, 3000, 2500, NULL);
             INSERT INTO agent_timeline_items (
                session_id, sequence, timeline_item_id, kind, source, timestamp_ms,
                payload_json, redaction_state, created_at_ms
             ) VALUES
             ('session_recent', 1, 'ti_r1', 'user_message', 'user', 1100,
              '{\"text\":\"Enable ControlMaster over slow jump host\"}', 'none', 1100),
             ('session_recent', 2, 'ti_r2', 'agent_message', 'agent', 1200,
              '{\"text\":\"Configured ControlMaster auto for jump host multiplexing\"}', 'none', 1200),
             ('session_recent', 3, 'ti_r3', 'agent_message', 'agent', 1300,
              '{\"text\":\"Verified ControlMaster socket on jump host\"}', 'none', 1300),
             ('session_recent', 4, 'ti_r4', 'agent_message', 'agent', 1400,
              '{\"text\":\"Fourth ControlMaster mention on jump host (capped)\"}', 'none', 1400),
             ('session_recent', 5, 'ti_r5', 'agent_message', 'agent', 1500,
              '{\"text\":\"Only mentions ControlMaster without second keyword\"}', 'none', 1500),
             ('session_older', 1, 'ti_o1', 'user_message', 'user', 900,
              '{\"data\":{\"text\":\"Earlier ControlMaster jump host debugging notes\"}}', 'none', 900),
             ('session_archived', 1, 'ti_a1', 'user_message', 'user', 2400,
              '{\"text\":\"Archived ControlMaster jump host thread\"}', 'none', 2400);",
        )
        .expect("seed search fixtures");
        drop(conn);

        assert!(
            search_sessions_in_database(&db_path, "   ", 20)
                .unwrap()
                .is_empty(),
            "blank queries must return no hits"
        );

        let hits = search_sessions_in_database(&db_path, "controlmaster JUMP", 20)
            .expect("run multi-term search");
        // Archived session excluded; session_recent capped at 3 hits; item 5 lacks 'jump';
        // session_older contributes 1 hit after session_recent.
        assert_eq!(hits.len(), 4, "hits={hits:?}");
        assert_eq!(hits[0].session_id.as_str(), "session_recent");
        assert_eq!(hits[1].session_id.as_str(), "session_recent");
        assert_eq!(hits[2].session_id.as_str(), "session_recent");
        assert_eq!(hits[3].session_id.as_str(), "session_older");
        assert!(
            hits.iter()
                .all(|hit| hit.session_id.as_str() != "session_archived"),
            "archived sessions must not leak into active search hits"
        );
        assert!(
            hits.iter()
                .all(|hit| hit.snippet.to_lowercase().contains("controlmaster")),
            "every hit must carry a focused snippet around the query"
        );

        let capped = search_sessions_in_database(&db_path, "controlmaster", 2).unwrap();
        assert_eq!(capped.len(), 2, "explicit limit must cap returned hits");
    }
}
