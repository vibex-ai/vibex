use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::agent::{
    AgentSession, AgentSessionSummary, AgentTimelineDisplaySettings, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, FetchTimelineRequest, ForkAgentSessionRequest,
    GetMessageSubmissionRequest, MessageSubmissionState, RenameAgentSessionRequest,
    ReplaceUserMessagePayload, ResolveElicitationRequest, ResolvePermissionRequest,
    SendAgentMessageRequest, SteerAgentMessageRequest, SteerAgentMessageResult,
};
use crate::agent_auth::{
    AgentAuthCatalog, AgentAuthContext, AgentAuthContextAuthenticateRequest,
    AgentAuthContextAuthenticateResult, AgentAuthContextCancelAuthenticationRequest,
    AgentAuthContextLogoutPreview, AgentAuthContextLogoutRequest, AgentAuthContextMutationResult,
    AgentAuthContextRefreshModelsRequest, AgentAuthContextVerifyRequest,
    AgentAuthenticationOperation,
};
use crate::agent_config::{
    AgentCatalogListResponse, AgentConfigStatus, AgentId, AgentManagedInstallState,
    AgentRefreshSnapshotRequest, AgentRefreshSnapshotResponse, AgentRuntimeOptionProbeRequest,
    AgentRuntimeOptionProbeResult, AgentRuntimeStatus, AgentSnapshotEntry,
    AgentUpdateConfigRequest,
};
use crate::agent_provider_runtime::{
    AgentRuntimeProbeCancelRequest, AgentRuntimeProbeListRequest, AgentRuntimeProbeRecord,
    AgentRuntimeProbeStartRequest,
};
use crate::automation_graph::{
    AutomationGraph, AutomationGraphCreateRequest, AutomationGraphDefinitionUpdateRequest,
    AutomationGraphListRequest, AutomationGraphStatus, AutomationGraphUpdateRequest, AutomationRun,
    AutomationRunCancelRequest, AutomationRunListRequest, AutomationRunResumeRequest,
    AutomationRunStartRequest, AutomationRunStep, AutomationRunStepListRequest,
};
use crate::error::VibexError;
use crate::file::{
    FileHexSliceRequest, FileHexSliceResponse, FileLinesWindowRequest, FileLinesWindowResponse,
    FileMutationRequest, FileReadRequest, FileReadResponse, FileSearchRequest, FileSearchResult,
    FileTreeEntry, FileTreeRequest, FileWriteBytesRequest, FileWriteBytesResponse,
    FileWriteRequest,
};
use crate::git::{
    GitApplyPatchRequest, GitBlameRequest, GitBlameResponse, GitBranchCheckoutRequest,
    GitBranchCreateRequest, GitBranchDeleteRequest, GitBranchListResponse, GitBranchRenameRequest,
    GitCommitDetail, GitCommitDetailRequest, GitCommitRequest, GitCommitResult, GitDiffRequest,
    GitDiffResponse, GitHistoryRequest, GitHistoryResponse, GitMergeRequest, GitMergeResult,
    GitProjectEligibility, GitRebaseRequest, GitRebaseResult, GitRemoteActionRequest,
    GitRemoteActionResult, GitStageRequest, GitStashAction, GitStashDetail, GitStashDetailRequest,
    GitStashRequest, GitStashResult, GitStatusSummary, GitWorktreeLifecycleSnapshot,
};
use crate::ids::{
    AgentAuthContextId, AgentRuntimeProbeId, CorrelationId, DeviceId, EventId, RequestId,
    RuntimeProcessId, TerminalId, VibexSessionId,
};
use crate::market::{
    MarketIcon, McpMarketIcon, McpMarketInstallRequest, McpMarketInstallResult,
    McpMarketSearchRequest, McpMarketSearchResponse, SkillMarketDocument,
    SkillMarketDocumentRequest, SkillMarketInstallRequest, SkillMarketInstallResult,
    SkillMarketSearchRequest, SkillMarketSearchResponse, SkillMarketSummaryRequest,
    SkillMarketSummaryResponse,
};
use crate::provider::{
    AcpProviderCatalogListResponse, AcpProviderConfig, AcpProviderProfileUpdateRequest,
    AgentModelProviderProfile, AgentModelProviderProfileCreateRequest,
    AgentModelProviderProfileSecretValueResponse,
    AgentModelProviderProfileSecretValueUpdateRequest, AgentModelProviderProfileUpdateRequest,
    Hook, HookCreateRequest, HookDeleteRequest, HookInstallPreview, HookInstallPreviewRequest,
    HookUpdateRequest, McpServer, McpServerAgentMatrix, McpServerAgentMatrixListRequest,
    McpServerCreateRequest, McpServerDeleteRequest, McpServerDiscoverRequest,
    McpServerDiscoveryResponse, McpServerImportRequest, McpServerImportResult,
    McpServerSetAgentMatrixRequest, McpServerUpdateRequest, McpServerValidateRequest,
    McpServerValidationResult, Prompt, PromptCreateRequest, PromptDeleteRequest,
    PromptUpdateRequest, PromptUsage, PromptUsageRecordRequest, PromptValidateRequest,
    PromptValidationResult, ProviderCapabilitySummary, ProviderFailoverRecommendation,
    ProviderFailoverRecommendationRequest, ProviderHealthSummary, ProviderInjectionPreview,
    ProviderInjectionPreviewRequest, ProviderNativeExportApplyRequest,
    ProviderNativeExportApplyResult, ProviderNativeExportListRequest, ProviderNativeExportPreview,
    ProviderNativeExportPreviewRequest, ProviderNativeExportRecordSummary,
    ProviderNativeExportRollbackRequest, ProviderNativeExportRollbackResult,
    ProviderNativeImportCreateRequest, ProviderNativeImportCreateResult,
    ProviderNativeImportPreview, ProviderNativeImportPreviewRequest, ProviderProfile,
    ProviderProfileDefaultScope, ProviderProfileSummary, ProviderRunHealthProbesRequest,
    ProviderRunHealthProbesResult, ProviderUsageListRequest, ProviderUsageSummary, Skill,
    SkillAgentMatrix, SkillAgentMatrixListRequest, SkillCreateRequest, SkillDeleteRequest,
    SkillDiscoverRequest, SkillDiscoveryResponse, SkillImportRequest, SkillImportResult,
    SkillSetAgentMatrixRequest, SkillUpdateRequest, SkillValidateRequest, SkillValidationResult,
};
use crate::provider_projection::{
    AgentModelProviderBinding, AgentProviderProjectionCapability,
    AgentProviderProjectionCapabilityRequest, AgentProviderProjectionPreview,
    AgentProviderProjectionPreviewRequest, AgentRuntimeProfile,
};
use crate::runtime::{
    AgentSessionRuntimeSelectionState, AgentSessionRuntimeSnapshot, AttachRuntimeRequest,
    AttachRuntimeResponse, CancelAgentSessionRuntimeSwitchRequest, DetachRuntimeRequest,
    DetachRuntimeResponse, GetRuntimeEventsRequest, RuntimeEventBatch, RuntimeProcessSnapshot,
    SessionRuntimeOptionCatalog, SessionRuntimeSelection, SetDesiredAgentSessionRuntimeRequest,
};
use crate::scheduled_task::{
    ScheduledTask, ScheduledTaskAttentionListRequest, ScheduledTaskAttentionSummary,
    ScheduledTaskAuditListRequest, ScheduledTaskAuditRecord, ScheduledTaskCreateRequest,
    ScheduledTaskListRequest, ScheduledTaskRun, ScheduledTaskRunListRequest,
    ScheduledTaskUpdateRequest,
};
use crate::terminal::{
    TerminalCreateRequest, TerminalResizeRequest, TerminalSession, TerminalSnapshot,
    TerminalWriteRequest,
};
use crate::time::unix_timestamp_ms;
use crate::timeline::{TimelineItem, TimelinePage};
use crate::ui_surface::{
    DismissUiSurfaceRequest, McpAppBridgeRequest, McpAppBridgeResponse, ReadUiSurfaceHtmlRequest,
    ReadUiSurfaceHtmlResponse, ReadUiSurfaceSnapshotRequest, ReadUiSurfaceSnapshotResponse,
    SetUiSurfacePinnedRequest, SubmitUiSurfaceRequest,
};
use crate::workspace::{OpenWorkspaceRequest, ProjectWorkspaceSummary};
use crate::{FetchTimelineItemRequest, FetchTurnIndexRequest, MessageAttachment, VibexUseMention};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl RemoteProtocolVersion {
    pub const fn foundation() -> Self {
        Self { major: 0, minor: 4 }
    }
}

impl Default for RemoteProtocolVersion {
    fn default() -> Self {
        Self::foundation()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCapabilitySummary {
    pub protocol_version: RemoteProtocolVersion,
    pub supports_pairing: bool,
    pub supports_auth: bool,
    pub supports_catch_up: bool,
    pub supports_agent_sessions: bool,
    #[serde(default)]
    pub supports_runtime_lifecycle: bool,
    #[serde(default)]
    pub supports_seamless_runtime_selection: bool,
    #[serde(default)]
    pub supports_agent_account_auth: bool,
    pub supports_workspace_files: bool,
    pub supports_git: bool,
    #[serde(default)]
    pub supports_worktree_read: bool,
    pub supports_terminal: bool,
    pub supports_provider_settings: bool,
    /// Provider, Agent runtime, binding, and Secret management mutations are
    /// exposed to full-control devices. Older runtimes omit the field.
    #[serde(default)]
    pub supports_provider_management: bool,
    /// Scheduled-task management is exposed to paired devices. Older runtimes
    /// omit the field.
    #[serde(default)]
    pub supports_scheduled_tasks: bool,
    /// Automation graph and run management is exposed to paired devices.
    #[serde(default)]
    pub supports_automation: bool,
    /// The aggregated Config Center read bundle is served to paired devices.
    #[serde(default)]
    pub supports_management_snapshot: bool,
    pub live_event_channels: Vec<RemoteLiveEventChannel>,
}

impl RemoteCapabilitySummary {
    pub fn foundation() -> Self {
        Self {
            protocol_version: RemoteProtocolVersion::foundation(),
            supports_pairing: true,
            supports_auth: true,
            supports_catch_up: true,
            supports_agent_sessions: false,
            supports_runtime_lifecycle: false,
            supports_seamless_runtime_selection: false,
            supports_agent_account_auth: false,
            supports_workspace_files: false,
            supports_git: false,
            supports_worktree_read: false,
            supports_terminal: false,
            supports_provider_settings: false,
            supports_provider_management: false,
            supports_scheduled_tasks: false,
            supports_automation: false,
            supports_management_snapshot: false,
            live_event_channels: vec![RemoteLiveEventChannel::System],
        }
    }

    pub fn with_agent_sessions() -> Self {
        let mut capabilities = Self::foundation();
        capabilities.supports_agent_sessions = true;
        capabilities
            .live_event_channels
            .push(RemoteLiveEventChannel::AgentSession);
        capabilities
    }

    pub fn with_agent_and_workbench() -> Self {
        let mut capabilities = Self::with_agent_sessions();
        capabilities.supports_workspace_files = true;
        capabilities.supports_git = true;
        capabilities.supports_worktree_read = true;
        capabilities.supports_terminal = true;
        capabilities
    }

    pub fn with_agent_workbench_and_provider() -> Self {
        let mut capabilities = Self::with_agent_and_workbench();
        capabilities.supports_provider_settings = true;
        capabilities.supports_provider_management = true;
        capabilities
            .live_event_channels
            .push(RemoteLiveEventChannel::Provider);
        capabilities
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDevicePermissionLevel {
    /// Colleague Bot-only link: permits only `PeerBotCollaborate` and
    /// tenant-filtered `bot_events.v1` frames (zero project/file/session reads).
    PeerBotOnly,
    ReadOnly,
    ApproveOnly,
    FullControl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDeviceStatus {
    Pending,
    Active,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceSummary {
    pub device_id: DeviceId,
    pub display_name: String,
    pub permission_level: RemoteDevicePermissionLevel,
    pub status: RemoteDeviceStatus,
    pub paired_at_ms: Option<i64>,
    pub last_seen_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeviceDetail {
    pub device_id: DeviceId,
    pub display_name: String,
    pub public_key: Option<String>,
    #[serde(default)]
    pub grant_revision: u64,
    pub permission_level: RemoteDevicePermissionLevel,
    pub status: RemoteDeviceStatus,
    pub paired_at_ms: Option<i64>,
    pub last_seen_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl RemoteDeviceDetail {
    pub fn summary(&self) -> RemoteDeviceSummary {
        RemoteDeviceSummary {
            device_id: self.device_id.clone(),
            display_name: self.display_name.clone(),
            permission_level: self.permission_level,
            status: self.status,
            paired_at_ms: self.paired_at_ms,
            last_seen_at_ms: self.last_seen_at_ms,
            revoked_at_ms: self.revoked_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePairingCode {
    pub pairing_id: RequestId,
    pub permission_level: RemoteDevicePermissionLevel,
    pub expires_at_ms: i64,
    pub claimed_device_id: Option<DeviceId>,
    pub created_at_ms: i64,
    pub claimed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCreatePairingCodeRequest {
    pub permission_level: RemoteDevicePermissionLevel,
    pub ttl_ms: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCreatePairingCodeResponse {
    pub pairing: RemotePairingCode,
    pub pairing_code: String,
}

impl fmt::Debug for RemoteCreatePairingCodeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteCreatePairingCodeResponse")
            .field("pairing", &self.pairing)
            .field("has_pairing_code", &!self.pairing_code.is_empty())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClaimPairingCodeRequest {
    pub pairing_code: String,
    pub display_name: String,
    pub public_key: Option<String>,
}

impl fmt::Debug for RemoteClaimPairingCodeRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteClaimPairingCodeRequest")
            .field("has_pairing_code", &!self.pairing_code.is_empty())
            .field("display_name", &self.display_name)
            .field("has_public_key", &self.public_key.is_some())
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClaimPairingCodeResponse {
    pub device: RemoteDeviceDetail,
    pub auth_token: String,
}

impl fmt::Debug for RemoteClaimPairingCodeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteClaimPairingCodeResponse")
            .field("device", &self.device)
            .field("has_auth_token", &!self.auth_token.is_empty())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRevokeDeviceRequest {
    pub device_id: DeviceId,
    pub reason: Option<String>,
}

/// Renames a paired device in the runtime's trust store.
///
/// The runtime owns the name, so the device's own surfaces read it back from
/// the runtime instead of keeping a second copy that could drift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRenameDeviceRequest {
    pub device_id: DeviceId,
    pub display_name: String,
}

/// Renames the runtime itself.
///
/// Every client of this runtime renders the published name, so this is the one
/// rename that reaches all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRenameRuntimeRequest {
    pub display_name: String,
}

/// Drops one trust-store record.
///
/// The record is the desktop's memory of a client, not the client itself: a
/// client that pairs again presents the same device identity and gets a fresh
/// row. Deleting an active record therefore revokes its grant first, while
/// deleting a revoked one only removes the row. Audit history is kept either
/// way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeleteDeviceRequest {
    pub device_id: DeviceId,
    pub reason: Option<String>,
}

/// Returns a revoked device to service.
///
/// The stored grant is kept, so a client that still holds the credential it was
/// paired with reconnects without pairing again. Restoring is the deliberate
/// undo of a revocation, and it is audited like one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRestoreDeviceRequest {
    pub device_id: DeviceId,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuthContext {
    pub device_id: DeviceId,
    pub display_name: String,
    pub permission_level: RemoteDevicePermissionLevel,
    /// The role stored with the device row. Omitted on the wire for ordinary
    /// clients so existing payloads are unchanged.
    #[serde(default, skip_serializing_if = "crate::RemoteDeviceRole::is_client")]
    pub device_role: crate::RemoteDeviceRole,
    pub authenticated_at_ms: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuthProof {
    pub device_id: DeviceId,
    pub auth_token: String,
}

impl fmt::Debug for RemoteAuthProof {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteAuthProof")
            .field("device_id", &self.device_id)
            .field("has_auth_token", &!self.auth_token.is_empty())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteActionClass {
    ReadProject,
    ReadAgentSession,
    ResolvePermission,
    ResolveElicitation,
    MutateAgentSession,
    MutateAgentAuthentication,
    MutateFile,
    MutateGit,
    MutateTerminal,
    ReadProviderSettings,
    MutateProviderSettings,
    ReadDeviceManagement,
    MutateDeviceManagement,
    /// Cross-instance Bot-to-Bot discovery, collaboration, and federated room turns.
    PeerBotCollaborate,
    /// Cross-instance worker delegation orchestration initiated by a paired PeerInstance.
    PeerDelegation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuditAction {
    PairingCodeCreated,
    PairingCodeClaimed,
    PairingCodeRejected,
    PairingOfferCreated,
    PairingOfferClaimed,
    PairingOfferCanceled,
    PairingOfferRejected,
    DeviceAuthenticated,
    DeviceAuthFailed,
    DeviceRevoked,
    DeviceRestored,
    DeviceDeleted,
    DeviceRenamed,
    RuntimeRenamed,
    PermissionAllowed,
    PermissionDenied,
    MutationAllowed,
    MutationDenied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuditTargetKind {
    PairingCode,
    PairingOffer,
    Device,
    Permission,
    Elicitation,
    AgentSession,
    AgentAuthentication,
    WorkspaceFile,
    Git,
    Terminal,
    ProviderSettings,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuditOutcome {
    Allowed,
    Denied,
    Failed,
    Created,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuditRecord {
    pub audit_id: RequestId,
    pub device_id: Option<DeviceId>,
    pub action: RemoteAuditAction,
    pub target_kind: RemoteAuditTargetKind,
    pub target_id: Option<String>,
    pub outcome: RemoteAuditOutcome,
    pub redacted_summary: String,
    pub request_id: Option<RequestId>,
    pub correlation_id: Option<CorrelationId>,
    pub created_at_ms: i64,
    /// How many events this record stands for.
    ///
    /// Every record is one event except an aggregated read audit, which counts
    /// the read-only requests one device made in one action class during one
    /// minute; its `created_at_ms` is the latest of them. The field is left out
    /// of the wire form when it is 1, and a record without it reads as 1, so
    /// older peers keep exchanging the records they always did.
    #[serde(
        default = "remote_audit_single_event",
        skip_serializing_if = "remote_audit_is_single_event"
    )]
    pub event_count: u32,
}

fn remote_audit_single_event() -> u32 {
    1
}

fn remote_audit_is_single_event(count: &u32) -> bool {
    *count == 1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuditListRequest {
    pub device_id: Option<DeviceId>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAuditListResponse {
    pub records: Vec<RemoteAuditRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAgentOperationKind {
    GetTeamSnapshot,
    GetSessionTree,
    SendMessageWithMentions,
    SetSessionAccess,
    DelegateSession,
    ControlGoal,
    ControlTeamTask,
    PresentTeam,
    AcknowledgeTeamEvents,
    BotRpc,
    ForgeRpc,
    PluginRpc,

    ListSessions,
    ListSessionsSince,
    ListArchivedSessions,
    GetSession,
    CreateSession,
    CreateTerminalSession,
    RenameSession,
    ArchiveSession,
    UnarchiveSession,
    DeleteSession,
    RestartTerminalSession,
    ForkSession,
    FetchTimeline,
    FetchTimelineItem,
    FetchTurnIndex,
    GetTimelineDisplaySettings,
    GetComposerDraft,
    ResolveOpaqueLocator,
    ListRuntimeOptions,
    ListAuthContexts,
    EnsureDefaultAuthContext,
    RefreshAuthMethods,
    UpdateAuthEnvironment,
    AuthenticateAgent,
    CancelAuthentication,
    ListAuthMethods,
    AuthenticateContext,
    GetAuthenticationOperation,
    ForwardAuthCallback,
    CancelContextAuthentication,
    VerifyAuthContext,
    RefreshAuthModels,
    PreviewAuthLogout,
    LogoutAuthContext,
    GetRuntimeSelection,
    SetDesiredRuntime,
    CancelRuntimeSwitch,
    GetMessageSubmission,
    DiscoverCommands,
    ExecuteCommand,
    LogoutAgent,
    ReplaceUserMessage,
    SendMessage,
    NativeSteeringSupported,
    SteerMessage,
    ContinueTurn,
    Interrupt,
    ResolvePermission,
    ResolveElicitation,
    SubmitUiSurface,
    DismissUiSurface,
    ReadUiSurfaceHtml,
    ReadUiSurfaceSnapshot,
    SetUiSurfacePinned,
    ProxyMcpAppBridge,
    CatchUp,
    GetRuntimeSnapshot,
    GetRuntimeProcessSnapshot,
    GetSessionTokenUsage,
    GetSessionTurnTokenUsage,
    UsageStatistics,
    GetSubscriptionQuota,
    ListSubscriptionQuotas,
    GetRuntimeEvents,
    AttachRuntime,
    DetachRuntime,
    GetSidebarOrganization,
    MutateSidebarOrganization,
    ExportSessionCloneBundle,
    ImportSessionCloneBundle,
    UploadSessionCloneArtifactChunk,
    DownloadSessionCloneArtifactChunk,
    GetAgentToolPreferences,
    SetAgentToolEnabled,
    SetTimelineDisplaySettings,
    SetComposerDraft,
    ScanLocalHistory,
    ImportLocalHistory,
    SearchSessions,
    StageAttachment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionListRequest {
    pub auth: RemoteAuthProof,
    pub include_archived: Option<bool>,
    /// Zero skips timeline reads and returns empty preview pages. Omitted
    /// limits default to 50; positive limits are clamped to 1..=500.
    pub timeline_limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionListResponse {
    pub sessions: Vec<AgentSessionSummary>,
}

/// Reads what changed in the root-session catalogue since a revision the
/// client already holds (capability `catalog_delta_v1`).
///
/// The catalogue is what `ListSessions { include_archived: false }` returns.
/// A client without a revision, or one from another `catalog_epoch`, sends
/// `None`/its old values and receives the whole catalogue with `full: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionsSinceRequest {
    pub auth: RemoteAuthProof,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_revision: Option<u64>,
}

/// The catalogue change between the request's revision and `revision`.
///
/// `full: true` replaces the client's catalogue with `upserted` (the whole
/// list, in `ListSessions` order); it is the answer whenever the revision fell
/// out of the server's change log, the epoch differs, or the client sent none.
/// Otherwise `upserted` holds the current row of every root session that
/// changed and `removed` every id that left the catalogue (deleted, archived,
/// or delegated); an id a client does not hold is ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionsSinceResponse {
    pub catalog_epoch: u64,
    pub revision: u64,
    #[serde(default)]
    pub full: bool,
    #[serde(default)]
    pub upserted: Vec<AgentSession>,
    #[serde(default)]
    pub removed: Vec<VibexSessionId>,
    /// The sidebar organisation projection changed; re-read it.
    #[serde(default)]
    pub sidebar_changed: bool,
    /// Projects or workspaces changed; re-read them.
    #[serde(default)]
    pub workspaces_changed: bool,
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentArchivedSessionListRequest {
    pub auth: RemoteAuthProof,
    /// Maximum top-level archived sessions to return, capped at 500.
    /// Zero returns an empty page.
    pub limit: u32,
    /// Number of top-level archived sessions to skip for pagination.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentArchivedSessionListResponse {
    pub sessions: Vec<AgentSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_count: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionDetailRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
    /// Zero skips the timeline preview; fetch history through the paginated
    /// timeline operation. Other values follow the session-list contract.
    pub timeline_limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionDetailResponse {
    pub session: AgentSession,
    pub latest_timeline: TimelinePage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCreateSessionRequest {
    pub auth: RemoteAuthProof,
    pub request: CreateAgentSessionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCreateSessionResponse {
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCreateTerminalSessionRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::CreateTerminalSessionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCreateTerminalSessionResponse {
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentForkSessionRequest {
    pub auth: RemoteAuthProof,
    pub request: ForkAgentSessionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentForkSessionResponse {
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineDisplaySettingsRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineDisplaySettingsResponse {
    pub settings: AgentTimelineDisplaySettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentComposerDraftRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentComposerDraftResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRenameSessionRequest {
    pub auth: RemoteAuthProof,
    pub request: RenameAgentSessionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRenameSessionResponse {
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionActionRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionActionResponse {
    pub completed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUnarchiveSessionResponse {
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRestartTerminalSessionResponse {
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineFetchRequest {
    pub auth: RemoteAuthProof,
    pub request: FetchTimelineRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineFetchResponse {
    pub page: TimelinePage,
}

/// Reads one timeline item at full payload depth over Remote v2.
///
/// A page carries summary payloads, so a paired client that opens a tool
/// activity asks for exactly the item it is about to render instead of
/// re-reading the window with every snapshot in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineItemFetchRequest {
    pub auth: RemoteAuthProof,
    pub request: FetchTimelineItemRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineItemFetchResponse {
    pub item: TimelineItem,
}

/// Reads a page of a session's user-turn index over Remote v2.
///
/// The paired client's turn list needs every turn of a conversation, and the
/// windowed timeline deliberately never holds every turn. This read is the
/// cheap answer: user-message rows only, bounded labels, paged from the newest
/// end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTurnIndexFetchRequest {
    pub auth: RemoteAuthProof,
    pub request: FetchTurnIndexRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTurnIndexFetchResponse {
    pub index: crate::TimelineTurnIndex,
}

/// The desktop resolves a push/deep-link locator after the client has
/// authenticated.  The locator is deliberately not interpreted by the Web
/// host; only the PC knows how it maps to an authoritative session or request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDeepLinkResolutionStatus {
    Resolved,
    NotFound,
    Expired,
    Revoked,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDeepLinkResolution {
    pub notification_id: String,
    pub status: RemoteDeepLinkResolutionStatus,
    pub session_id: Option<VibexSessionId>,
    pub permission_request_id: Option<RequestId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDeepLinkResolveRequest {
    pub auth: RemoteAuthProof,
    pub notification_id: String,
    pub opaque_locator: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDeepLinkResolveResponse {
    pub resolution: RemoteDeepLinkResolution,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeSelectionRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeSelectionResponse {
    pub state: AgentSessionRuntimeSelectionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeOptionsRequest {
    pub auth: RemoteAuthProof,
    /// Older clients omit this field and receive a Provider-only projection so
    /// they never deserialize an authentication-source variant they do not know.
    #[serde(default)]
    pub supports_agent_account_auth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeOptionsResponse {
    pub catalog: SessionRuntimeOptionCatalog,
}

/// Seeds the per-Agent authentication context if the authority has none.
///
/// The Config Center needs a context before it can show or change credentials,
/// and the authority owns that row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentEnsureDefaultAuthContextRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentEnsureDefaultAuthContextResponse {
    pub context: AgentAuthContext,
}

/// Re-probes the authentication methods an Agent advertises.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRefreshAuthMethodsRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRefreshAuthMethodsResponse {
    pub catalog: AgentAuthCatalog,
}

/// Carries the credentials an Agent sign-in method collected to the
/// authoritative runtime, which owns the Provider profile they belong to.
///
/// Same posture as [`RemoteProviderCredentialSecretMutationRequest`]: this is a
/// wire type that may contain Secret values, the transport is always E2EE or
/// TLS, `Debug` never prints a value, and the runtime stores them in its own
/// secret store before answering with the redacted profile.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateAuthEnvironmentRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
    pub provider_profile_id: crate::ProviderProfileId,
    pub method_id: String,
    pub values: Vec<RemoteAgentAuthEnvironmentValue>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthEnvironmentValue {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub clear: bool,
}

impl fmt::Debug for RemoteAgentAuthEnvironmentValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteAgentAuthEnvironmentValue")
            .field("name", &self.name)
            .field("has_value", &self.value.is_some())
            .field("secret", &self.secret)
            .field("optional", &self.optional)
            .field("clear", &self.clear)
            .finish()
    }
}

impl fmt::Debug for RemoteAgentUpdateAuthEnvironmentRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteAgentUpdateAuthEnvironmentRequest")
            .field("auth", &self.auth)
            .field("agent_id", &self.agent_id)
            .field("provider_profile_id", &self.provider_profile_id)
            .field("method_id", &self.method_id)
            .field("value_count", &self.values.len())
            .finish()
    }
}

impl RemoteAgentUpdateAuthEnvironmentRequest {
    pub fn from_request(
        auth: RemoteAuthProof,
        request: crate::AgentAuthEnvironmentUpdateRequest,
    ) -> Self {
        Self {
            auth,
            agent_id: request.agent_id,
            provider_profile_id: request.provider_profile_id,
            method_id: request.method_id,
            values: request
                .values
                .into_iter()
                .map(|value| RemoteAgentAuthEnvironmentValue {
                    name: value.name,
                    value: value.value,
                    secret: value.secret,
                    optional: value.optional,
                    clear: value.clear,
                })
                .collect(),
        }
    }

    pub fn into_request(self) -> crate::AgentAuthEnvironmentUpdateRequest {
        crate::AgentAuthEnvironmentUpdateRequest {
            agent_id: self.agent_id,
            provider_profile_id: self.provider_profile_id,
            method_id: self.method_id,
            values: self
                .values
                .into_iter()
                .map(|value| crate::AgentAuthEnvironmentValue {
                    name: value.name,
                    value: value.value,
                    secret: value.secret,
                    optional: value.optional,
                    clear: value.clear,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateAuthEnvironmentResponse {
    pub profile: crate::ProviderProfile,
}

/// Runs the legacy per-Agent interactive sign-in for a Provider profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthenticateRequest {
    pub auth: RemoteAuthProof,
    pub operation_id: crate::AgentAuthenticationOperationId,
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<crate::ProviderProfileId>,
    pub method_id: String,
}

impl RemoteAgentAuthenticateRequest {
    pub fn from_request(auth: RemoteAuthProof, request: crate::AgentAuthenticateRequest) -> Self {
        Self {
            auth,
            operation_id: request.operation_id,
            agent_id: request.agent_id,
            provider_profile_id: request.provider_profile_id,
            method_id: request.method_id,
        }
    }

    pub fn into_request(self) -> crate::AgentAuthenticateRequest {
        crate::AgentAuthenticateRequest {
            operation_id: self.operation_id,
            agent_id: self.agent_id,
            provider_profile_id: self.provider_profile_id,
            method_id: self.method_id,
            extra_env: Vec::new(),
            extra_env_unsets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthenticateResponse {
    pub method_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<crate::TerminalAuthActionDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCancelAuthenticationRequest {
    pub auth: RemoteAuthProof,
    pub operation_id: crate::AgentAuthenticationOperationId,
    pub agent_id: AgentId,
}

impl RemoteAgentCancelAuthenticationRequest {
    pub fn from_request(
        auth: RemoteAuthProof,
        request: crate::AgentAuthenticationCancelRequest,
    ) -> Self {
        Self {
            auth,
            operation_id: request.operation_id,
            agent_id: request.agent_id,
        }
    }

    pub fn into_request(self) -> crate::AgentAuthenticationCancelRequest {
        crate::AgentAuthenticationCancelRequest {
            operation_id: self.operation_id,
            agent_id: self.agent_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCancelAuthenticationResponse {
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthContextListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthContextListResponse {
    pub contexts: Vec<AgentAuthContext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthMethodListRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: crate::AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthMethodListResponse {
    pub catalog: AgentAuthCatalog,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthenticateContextRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentAuthContextAuthenticateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthenticateContextResponse {
    pub result: AgentAuthContextAuthenticateResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthenticationOperationRequest {
    pub auth: RemoteAuthProof,
    pub operation_id: crate::AgentAuthenticationOperationId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthenticationOperationResponse {
    pub operation: AgentAuthenticationOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentForwardAuthCallbackRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentAuthCallbackForwardRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentForwardAuthCallbackResponse {
    pub response: crate::AgentAuthCallbackForwardResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCancelContextAuthenticationRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentAuthContextCancelAuthenticationRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthContextMutationResponse {
    pub result: AgentAuthContextMutationResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentVerifyAuthContextRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentAuthContextVerifyRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRefreshAuthModelsRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentAuthContextRefreshModelsRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthLogoutPreviewRequest {
    pub auth: RemoteAuthProof,
    pub auth_context_id: AgentAuthContextId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAuthLogoutPreviewResponse {
    pub preview: AgentAuthContextLogoutPreview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentLogoutAuthContextRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentAuthContextLogoutRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSetDesiredRuntimeRequest {
    pub auth: RemoteAuthProof,
    pub request: SetDesiredAgentSessionRuntimeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSetDesiredRuntimeResponse {
    pub state: AgentSessionRuntimeSelectionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCancelRuntimeSwitchRequest {
    pub auth: RemoteAuthProof,
    pub request: CancelAgentSessionRuntimeSwitchRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCancelRuntimeSwitchResponse {
    pub state: AgentSessionRuntimeSelectionState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeSnapshotRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeSnapshotResponse {
    pub snapshot: AgentSessionRuntimeSnapshot,
}

/// Live token counters for one session. The authority merges its persisted
/// usage facts with the currently attached runtime, so a paired client sees
/// the same snapshot the local workbench does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionTokenUsageRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionTokenUsageResponse {
    pub usage: Option<crate::AgentTokenUsage>,
}

/// Per-turn token usage records for one session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionTurnTokenUsageRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionTurnTokenUsageResponse {
    pub turns: Vec<crate::AgentSessionTurnTokenUsage>,
}

/// Aggregated Agent usage for the Usage view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUsageStatisticsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentUsageStatisticsRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUsageStatisticsResponse {
    pub statistics: crate::AgentUsageStatistics,
}

/// Native logged-in subscription quota snapshot for one Agent on the authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSubscriptionQuotaRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
    #[serde(default)]
    pub force_refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSubscriptionQuotaResponse {
    pub quota: crate::AgentSubscriptionQuota,
}

/// Native logged-in subscription quota snapshots across supported Agents on the authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSubscriptionQuotaListRequest {
    pub auth: RemoteAuthProof,
    #[serde(default)]
    pub force_refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSubscriptionQuotaListResponse {
    pub list: crate::AgentSubscriptionQuotaList,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProcessSnapshotRequest {
    pub auth: RemoteAuthProof,
    pub process_id: RuntimeProcessId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProcessSnapshotResponse {
    pub snapshot: RuntimeProcessSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeEventsRequest {
    pub auth: RemoteAuthProof,
    pub request: GetRuntimeEventsRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeEventsResponse {
    pub batch: RuntimeEventBatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAttachRuntimeRequest {
    pub auth: RemoteAuthProof,
    pub request: AttachRuntimeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentAttachRuntimeResponse {
    pub response: AttachRuntimeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDetachRuntimeRequest {
    pub auth: RemoteAuthProof,
    pub request: DetachRuntimeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDetachRuntimeResponse {
    pub response: DetachRuntimeResponse,
}

/// Releases the credentials stored for one Agent and Provider profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentLogoutRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_profile_id: Option<crate::ProviderProfileId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentLogoutResponse {
    pub logged_out: bool,
}

/// Resolves one composer trigger against the authority's Agent catalogue,
/// workspace file tree and Skills.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDiscoverCommandsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentCommandDiscoverRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDiscoverCommandsResponse {
    pub discovery: crate::AgentCommandDiscovery,
}

/// Executes one composer command resolved against the authority's catalogue,
/// so a remote client never runs a command against a runtime it does not own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentExecuteCommandRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentCommandExecuteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentExecuteCommandResponse {
    pub result: crate::AgentCommandExecuteResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentMessageSubmissionRequest {
    pub auth: RemoteAuthProof,
    pub request: GetMessageSubmissionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentMessageSubmissionResponse {
    pub submission: MessageSubmissionState,
}

/// Replaces the latest user message of a session and re-runs the turn.
///
/// The desktop timeline editor rewrites the last user message, so the mutation
/// has to reach the authority that owns the session timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReplaceUserMessageRequest {
    pub auth: RemoteAuthProof,
    #[serde(flatten)]
    pub payload: ReplaceUserMessagePayload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReplaceUserMessageResponse {
    pub items: Vec<TimelineItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSendMessageRequest {
    pub auth: RemoteAuthProof,
    pub request: SendAgentMessageRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSendMessageResponse {
    pub appended_items: Vec<TimelineItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentNativeSteeringSupportedRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentNativeSteeringSupportedResponse {
    pub supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSteerMessageRequest {
    pub auth: RemoteAuthProof,
    pub request: SteerAgentMessageRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSteerMessageResponse {
    pub result: SteerAgentMessageResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentContinueTurnRequest {
    pub auth: RemoteAuthProof,
    pub request: ContinueAgentTurnRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentContinueTurnResponse {
    pub appended_items: Vec<TimelineItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentInterruptRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentInterruptResponse {
    pub interrupted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentResolvePermissionRequest {
    pub auth: RemoteAuthProof,
    pub request: ResolvePermissionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentResolvePermissionResponse {
    pub item: TimelineItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentResolveElicitationRequest {
    pub auth: RemoteAuthProof,
    pub request: ResolveElicitationRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentResolveElicitationResponse {
    pub item: TimelineItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSubmitUiSurfaceRequest {
    pub auth: RemoteAuthProof,
    pub request: SubmitUiSurfaceRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSubmitUiSurfaceResponse {
    pub item: TimelineItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDismissUiSurfaceRequest {
    pub auth: RemoteAuthProof,
    pub request: DismissUiSurfaceRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDismissUiSurfaceResponse {
    pub item: TimelineItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReadUiSurfaceHtmlRequest {
    pub auth: RemoteAuthProof,
    pub request: ReadUiSurfaceHtmlRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReadUiSurfaceHtmlResponse {
    pub response: ReadUiSurfaceHtmlResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReadUiSurfaceSnapshotRequest {
    pub auth: RemoteAuthProof,
    pub request: ReadUiSurfaceSnapshotRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentReadUiSurfaceSnapshotResponse {
    pub response: ReadUiSurfaceSnapshotResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSetUiSurfacePinnedRequest {
    pub auth: RemoteAuthProof,
    pub request: SetUiSurfacePinnedRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSetUiSurfacePinnedResponse {
    pub item: TimelineItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProxyMcpAppBridgeRequest {
    pub auth: RemoteAuthProof,
    pub request: McpAppBridgeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProxyMcpAppBridgeResponse {
    pub response: McpAppBridgeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentTimelineCursor {
    pub session_id: VibexSessionId,
    pub after_sequence: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCatchUpRequest {
    pub auth: RemoteAuthProof,
    pub cursors: Vec<RemoteAgentTimelineCursor>,
    pub limit: Option<u32>,
    /// Most timeline bytes the whole answer may carry, across every cursor.
    /// The server clamps it to `REMOTE_TIMELINE_PAGE_MAX_BYTES` and always
    /// sends at least one item when one is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCatchUpResponse {
    pub events: Vec<RemoteLiveEventEnvelope>,
    /// Where each cursor continues from. A cursor the byte budget did not
    /// reach comes back unchanged.
    pub next_cursors: Vec<RemoteAgentTimelineCursor>,
    pub compacted: bool,
    /// Whether some cursor has more to read from `next_cursors`. `None` from
    /// a server too old to say; a reader then continues until a page is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_more: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentExportSessionCloneBundleRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::SessionCloneExportRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentExportSessionCloneBundleResponse {
    pub bundle: crate::SessionCloneBundle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentImportSessionCloneBundleRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::SessionCloneImportRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentImportSessionCloneBundleResponse {
    pub result: crate::SessionCloneImportResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUploadSessionCloneArtifactChunkRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::SessionCloneUploadArtifactChunkRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUploadSessionCloneArtifactChunkResponse {
    pub response: crate::SessionCloneUploadArtifactChunkResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDownloadSessionCloneArtifactChunkRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::SessionCloneDownloadArtifactChunkRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDownloadSessionCloneArtifactChunkResponse {
    pub response: crate::SessionCloneDownloadArtifactChunkResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteAgentRequest {
    GetTeamSnapshot(crate::RemoteTeamReadRequest<crate::TeamSnapshotRequest>),
    GetSessionTree(crate::RemoteTeamReadRequest<crate::SessionTreeRequest>),
    SendMessageWithMentions(crate::RemoteTeamMutationRequest<crate::HumanAgentMessageRequest>),
    SetSessionAccess(crate::RemoteTeamMutationRequest<crate::SessionAccessRequest>),
    DelegateSession(crate::RemoteTeamMutationRequest<crate::HumanDelegationRequest>),
    /// Pause, resume, or clear the goal the Agent is working toward. The
    /// desktop calls the local manager for this; a paired client has to be
    /// able to say the same thing, or a goal set on the phone can only be
    /// watched.
    ControlGoal(crate::RemoteTeamMutationRequest<crate::AgentGoalControlRequest>),
    ControlTeamTask(crate::RemoteTeamMutationRequest<crate::TeamTaskControlRequest>),
    PresentTeam(crate::RemoteTeamMutationRequest<crate::TeamPresentationRequest>),
    AcknowledgeTeamEvents(crate::RemoteTeamMutationRequest<crate::TeamAcknowledgeRequest>),
    BotRpc(crate::RemoteBotRpcRequest),
    ForgeRpc(crate::RemoteForgeRpcRequest),
    PluginRpc(crate::RemotePluginRpcRequest),

    ListSessions(RemoteAgentSessionListRequest),
    /// Sent only to a runtime that advertises `catalog_delta_v1`: an older one
    /// rejects the unknown variant.
    ListSessionsSince(RemoteAgentSessionsSinceRequest),
    ListArchivedSessions(RemoteAgentArchivedSessionListRequest),
    GetSession(RemoteAgentSessionDetailRequest),
    CreateSession(RemoteAgentCreateSessionRequest),
    CreateTerminalSession(RemoteAgentCreateTerminalSessionRequest),
    ForkSession(RemoteAgentForkSessionRequest),
    RenameSession(RemoteAgentRenameSessionRequest),
    ArchiveSession(RemoteAgentSessionActionRequest),
    UnarchiveSession(RemoteAgentSessionActionRequest),
    DeleteSession(RemoteAgentSessionActionRequest),
    RestartTerminalSession(RemoteAgentSessionActionRequest),
    FetchTimeline(RemoteAgentTimelineFetchRequest),
    FetchTimelineItem(RemoteAgentTimelineItemFetchRequest),
    FetchTurnIndex(RemoteAgentTurnIndexFetchRequest),
    GetTimelineDisplaySettings(RemoteAgentTimelineDisplaySettingsRequest),
    GetComposerDraft(RemoteAgentComposerDraftRequest),
    ResolveOpaqueLocator(RemoteAgentDeepLinkResolveRequest),
    ListRuntimeOptions(RemoteAgentRuntimeOptionsRequest),
    ListAuthContexts(RemoteAgentAuthContextListRequest),
    EnsureDefaultAuthContext(RemoteAgentEnsureDefaultAuthContextRequest),
    RefreshAuthMethods(RemoteAgentRefreshAuthMethodsRequest),
    UpdateAuthEnvironment(RemoteAgentUpdateAuthEnvironmentRequest),
    AuthenticateAgent(RemoteAgentAuthenticateRequest),
    CancelAuthentication(RemoteAgentCancelAuthenticationRequest),
    ListAuthMethods(RemoteAgentAuthMethodListRequest),
    AuthenticateContext(RemoteAgentAuthenticateContextRequest),
    GetAuthenticationOperation(RemoteAgentAuthenticationOperationRequest),
    ForwardAuthCallback(RemoteAgentForwardAuthCallbackRequest),
    CancelContextAuthentication(RemoteAgentCancelContextAuthenticationRequest),
    VerifyAuthContext(RemoteAgentVerifyAuthContextRequest),
    RefreshAuthModels(RemoteAgentRefreshAuthModelsRequest),
    PreviewAuthLogout(RemoteAgentAuthLogoutPreviewRequest),
    LogoutAuthContext(RemoteAgentLogoutAuthContextRequest),
    GetRuntimeSelection(RemoteAgentRuntimeSelectionRequest),
    SetDesiredRuntime(RemoteAgentSetDesiredRuntimeRequest),
    CancelRuntimeSwitch(RemoteAgentCancelRuntimeSwitchRequest),
    GetMessageSubmission(RemoteAgentMessageSubmissionRequest),
    DiscoverCommands(RemoteAgentDiscoverCommandsRequest),
    ExecuteCommand(RemoteAgentExecuteCommandRequest),
    LogoutAgent(RemoteAgentLogoutRequest),
    ReplaceUserMessage(RemoteAgentReplaceUserMessageRequest),
    SendMessage(RemoteAgentSendMessageRequest),
    NativeSteeringSupported(RemoteAgentNativeSteeringSupportedRequest),
    SteerMessage(RemoteAgentSteerMessageRequest),
    ContinueTurn(RemoteAgentContinueTurnRequest),
    Interrupt(RemoteAgentInterruptRequest),
    ResolvePermission(RemoteAgentResolvePermissionRequest),
    ResolveElicitation(RemoteAgentResolveElicitationRequest),
    SubmitUiSurface(RemoteAgentSubmitUiSurfaceRequest),
    DismissUiSurface(RemoteAgentDismissUiSurfaceRequest),
    ReadUiSurfaceHtml(RemoteAgentReadUiSurfaceHtmlRequest),
    ReadUiSurfaceSnapshot(RemoteAgentReadUiSurfaceSnapshotRequest),
    SetUiSurfacePinned(RemoteAgentSetUiSurfacePinnedRequest),
    ProxyMcpAppBridge(RemoteAgentProxyMcpAppBridgeRequest),
    CatchUp(RemoteAgentCatchUpRequest),
    GetRuntimeSnapshot(RemoteAgentRuntimeSnapshotRequest),
    GetRuntimeProcessSnapshot(RemoteAgentRuntimeProcessSnapshotRequest),
    GetSessionTokenUsage(RemoteAgentSessionTokenUsageRequest),
    GetSessionTurnTokenUsage(RemoteAgentSessionTurnTokenUsageRequest),
    UsageStatistics(RemoteAgentUsageStatisticsRequest),
    GetSubscriptionQuota(RemoteAgentSubscriptionQuotaRequest),
    ListSubscriptionQuotas(RemoteAgentSubscriptionQuotaListRequest),
    GetRuntimeEvents(RemoteAgentRuntimeEventsRequest),
    AttachRuntime(RemoteAgentAttachRuntimeRequest),
    DetachRuntime(RemoteAgentDetachRuntimeRequest),
    GetSidebarOrganization(RemoteSidebarOrganizationRequest),
    MutateSidebarOrganization(RemoteSidebarOrganizationMutateRequest),
    ExportSessionCloneBundle(RemoteAgentExportSessionCloneBundleRequest),
    ImportSessionCloneBundle(RemoteAgentImportSessionCloneBundleRequest),
    UploadSessionCloneArtifactChunk(RemoteAgentUploadSessionCloneArtifactChunkRequest),
    DownloadSessionCloneArtifactChunk(RemoteAgentDownloadSessionCloneArtifactChunkRequest),
    GetAgentToolPreferences(RemoteAgentToolPreferencesRequest),
    SetAgentToolEnabled(RemoteAgentToolPreferenceUpdateRequest),
    SetTimelineDisplaySettings(RemoteAgentSetTimelineDisplaySettingsRequest),
    SetComposerDraft(RemoteAgentSetComposerDraftRequest),
    ScanLocalHistory(RemoteAgentScanLocalHistoryRequest),
    ImportLocalHistory(RemoteAgentImportLocalHistoryRequest),
    SearchSessions(RemoteAgentSearchSessionsRequest),
    StageAttachment(RemoteAgentStageAttachmentRequest),
}

impl RemoteAgentRequest {
    /// Whether the request only reads, so cancelling it part-way leaves
    /// nothing behind. The Remote gateway cancels only these when an RPC
    /// times out or its connection closes; every other request runs to
    /// completion. The match is exhaustive so a new request has to be
    /// classified here. When unsure, a request is not read-only: finishing it
    /// costs a worker, cutting it short could apply half a change.
    pub const fn is_read_only(&self) -> bool {
        match self {
            Self::GetTeamSnapshot(_)
            | Self::GetSessionTree(_)
            | Self::ListSessions(_)
            | Self::ListSessionsSince(_)
            | Self::ListArchivedSessions(_)
            | Self::GetSession(_)
            | Self::FetchTimeline(_)
            | Self::FetchTimelineItem(_)
            | Self::FetchTurnIndex(_)
            | Self::GetTimelineDisplaySettings(_)
            | Self::GetComposerDraft(_)
            | Self::ResolveOpaqueLocator(_)
            | Self::ListRuntimeOptions(_)
            | Self::ListAuthContexts(_)
            | Self::ListAuthMethods(_)
            | Self::GetAuthenticationOperation(_)
            | Self::PreviewAuthLogout(_)
            | Self::GetRuntimeSelection(_)
            | Self::GetMessageSubmission(_)
            | Self::NativeSteeringSupported(_)
            | Self::DiscoverCommands(_)
            | Self::ReadUiSurfaceHtml(_)
            | Self::ReadUiSurfaceSnapshot(_)
            | Self::CatchUp(_)
            | Self::GetRuntimeSnapshot(_)
            | Self::GetRuntimeProcessSnapshot(_)
            | Self::GetSessionTokenUsage(_)
            | Self::GetSessionTurnTokenUsage(_)
            | Self::UsageStatistics(_)
            | Self::GetSubscriptionQuota(_)
            | Self::ListSubscriptionQuotas(_)
            | Self::GetRuntimeEvents(_)
            | Self::GetSidebarOrganization(_)
            | Self::DownloadSessionCloneArtifactChunk(_)
            | Self::GetAgentToolPreferences(_)
            | Self::ScanLocalHistory(_)
            | Self::SearchSessions(_) => true,
            Self::BotRpc(request) => request.request.is_read_only(),
            Self::ForgeRpc(request) => request.request.is_read_only(),
            Self::PluginRpc(request) => request.request.is_read_only(),
            Self::SendMessageWithMentions(_)
            | Self::SetSessionAccess(_)
            | Self::DelegateSession(_)
            | Self::ControlGoal(_)
            | Self::ControlTeamTask(_)
            | Self::PresentTeam(_)
            | Self::AcknowledgeTeamEvents(_)
            | Self::CreateSession(_)
            | Self::CreateTerminalSession(_)
            | Self::ForkSession(_)
            | Self::RenameSession(_)
            | Self::ArchiveSession(_)
            | Self::UnarchiveSession(_)
            | Self::DeleteSession(_)
            | Self::RestartTerminalSession(_)
            | Self::EnsureDefaultAuthContext(_)
            | Self::RefreshAuthMethods(_)
            | Self::UpdateAuthEnvironment(_)
            | Self::AuthenticateAgent(_)
            | Self::CancelAuthentication(_)
            | Self::AuthenticateContext(_)
            | Self::ForwardAuthCallback(_)
            | Self::CancelContextAuthentication(_)
            | Self::VerifyAuthContext(_)
            | Self::RefreshAuthModels(_)
            | Self::LogoutAuthContext(_)
            | Self::SetDesiredRuntime(_)
            | Self::CancelRuntimeSwitch(_)
            | Self::ExecuteCommand(_)
            | Self::LogoutAgent(_)
            | Self::ReplaceUserMessage(_)
            | Self::SendMessage(_)
            | Self::SteerMessage(_)
            | Self::ContinueTurn(_)
            | Self::Interrupt(_)
            | Self::ResolvePermission(_)
            | Self::ResolveElicitation(_)
            | Self::SubmitUiSurface(_)
            | Self::DismissUiSurface(_)
            | Self::SetUiSurfacePinned(_)
            | Self::ProxyMcpAppBridge(_)
            | Self::AttachRuntime(_)
            | Self::DetachRuntime(_)
            | Self::MutateSidebarOrganization(_)
            | Self::ExportSessionCloneBundle(_)
            | Self::ImportSessionCloneBundle(_)
            | Self::UploadSessionCloneArtifactChunk(_)
            | Self::SetAgentToolEnabled(_)
            | Self::SetTimelineDisplaySettings(_)
            | Self::SetComposerDraft(_)
            | Self::ImportLocalHistory(_)
            | Self::StageAttachment(_) => false,
        }
    }

    pub const fn operation_kind(&self) -> RemoteAgentOperationKind {
        match self {
            Self::GetTeamSnapshot(_) => RemoteAgentOperationKind::GetTeamSnapshot,
            Self::GetSessionTree(_) => RemoteAgentOperationKind::GetSessionTree,
            Self::SendMessageWithMentions(_) => RemoteAgentOperationKind::SendMessageWithMentions,
            Self::SetSessionAccess(_) => RemoteAgentOperationKind::SetSessionAccess,
            Self::DelegateSession(_) => RemoteAgentOperationKind::DelegateSession,
            Self::ControlGoal(_) => RemoteAgentOperationKind::ControlGoal,
            Self::ControlTeamTask(_) => RemoteAgentOperationKind::ControlTeamTask,
            Self::PresentTeam(_) => RemoteAgentOperationKind::PresentTeam,
            Self::AcknowledgeTeamEvents(_) => RemoteAgentOperationKind::AcknowledgeTeamEvents,
            Self::BotRpc(_) => RemoteAgentOperationKind::BotRpc,
            Self::ForgeRpc(_) => RemoteAgentOperationKind::ForgeRpc,
            Self::PluginRpc(_) => RemoteAgentOperationKind::PluginRpc,

            Self::ListSessions(_) => RemoteAgentOperationKind::ListSessions,
            Self::ListSessionsSince(_) => RemoteAgentOperationKind::ListSessionsSince,
            Self::ListArchivedSessions(_) => RemoteAgentOperationKind::ListArchivedSessions,
            Self::GetSession(_) => RemoteAgentOperationKind::GetSession,
            Self::CreateSession(_) => RemoteAgentOperationKind::CreateSession,
            Self::CreateTerminalSession(_) => RemoteAgentOperationKind::CreateTerminalSession,
            Self::ForkSession(_) => RemoteAgentOperationKind::ForkSession,
            Self::RenameSession(_) => RemoteAgentOperationKind::RenameSession,
            Self::ArchiveSession(_) => RemoteAgentOperationKind::ArchiveSession,
            Self::UnarchiveSession(_) => RemoteAgentOperationKind::UnarchiveSession,
            Self::DeleteSession(_) => RemoteAgentOperationKind::DeleteSession,
            Self::RestartTerminalSession(_) => RemoteAgentOperationKind::RestartTerminalSession,
            Self::FetchTimeline(_) => RemoteAgentOperationKind::FetchTimeline,
            Self::FetchTimelineItem(_) => RemoteAgentOperationKind::FetchTimelineItem,
            Self::FetchTurnIndex(_) => RemoteAgentOperationKind::FetchTurnIndex,
            Self::GetTimelineDisplaySettings(_) => {
                RemoteAgentOperationKind::GetTimelineDisplaySettings
            }
            Self::GetComposerDraft(_) => RemoteAgentOperationKind::GetComposerDraft,
            Self::ResolveOpaqueLocator(_) => RemoteAgentOperationKind::ResolveOpaqueLocator,
            Self::ListRuntimeOptions(_) => RemoteAgentOperationKind::ListRuntimeOptions,
            Self::ListAuthContexts(_) => RemoteAgentOperationKind::ListAuthContexts,
            Self::EnsureDefaultAuthContext(_) => RemoteAgentOperationKind::EnsureDefaultAuthContext,
            Self::RefreshAuthMethods(_) => RemoteAgentOperationKind::RefreshAuthMethods,
            Self::UpdateAuthEnvironment(_) => RemoteAgentOperationKind::UpdateAuthEnvironment,
            Self::AuthenticateAgent(_) => RemoteAgentOperationKind::AuthenticateAgent,
            Self::CancelAuthentication(_) => RemoteAgentOperationKind::CancelAuthentication,
            Self::ListAuthMethods(_) => RemoteAgentOperationKind::ListAuthMethods,
            Self::AuthenticateContext(_) => RemoteAgentOperationKind::AuthenticateContext,
            Self::GetAuthenticationOperation(_) => {
                RemoteAgentOperationKind::GetAuthenticationOperation
            }
            Self::ForwardAuthCallback(_) => RemoteAgentOperationKind::ForwardAuthCallback,
            Self::CancelContextAuthentication(_) => {
                RemoteAgentOperationKind::CancelContextAuthentication
            }
            Self::VerifyAuthContext(_) => RemoteAgentOperationKind::VerifyAuthContext,
            Self::RefreshAuthModels(_) => RemoteAgentOperationKind::RefreshAuthModels,
            Self::PreviewAuthLogout(_) => RemoteAgentOperationKind::PreviewAuthLogout,
            Self::LogoutAuthContext(_) => RemoteAgentOperationKind::LogoutAuthContext,
            Self::GetRuntimeSelection(_) => RemoteAgentOperationKind::GetRuntimeSelection,
            Self::SetDesiredRuntime(_) => RemoteAgentOperationKind::SetDesiredRuntime,
            Self::CancelRuntimeSwitch(_) => RemoteAgentOperationKind::CancelRuntimeSwitch,
            Self::GetMessageSubmission(_) => RemoteAgentOperationKind::GetMessageSubmission,
            Self::DiscoverCommands(_) => RemoteAgentOperationKind::DiscoverCommands,
            Self::ExecuteCommand(_) => RemoteAgentOperationKind::ExecuteCommand,
            Self::LogoutAgent(_) => RemoteAgentOperationKind::LogoutAgent,
            Self::ReplaceUserMessage(_) => RemoteAgentOperationKind::ReplaceUserMessage,
            Self::SendMessage(_) => RemoteAgentOperationKind::SendMessage,
            Self::NativeSteeringSupported(_) => RemoteAgentOperationKind::NativeSteeringSupported,
            Self::SteerMessage(_) => RemoteAgentOperationKind::SteerMessage,
            Self::ContinueTurn(_) => RemoteAgentOperationKind::ContinueTurn,
            Self::Interrupt(_) => RemoteAgentOperationKind::Interrupt,
            Self::ResolvePermission(_) => RemoteAgentOperationKind::ResolvePermission,
            Self::ResolveElicitation(_) => RemoteAgentOperationKind::ResolveElicitation,
            Self::SubmitUiSurface(_) => RemoteAgentOperationKind::SubmitUiSurface,
            Self::DismissUiSurface(_) => RemoteAgentOperationKind::DismissUiSurface,
            Self::ReadUiSurfaceHtml(_) => RemoteAgentOperationKind::ReadUiSurfaceHtml,
            Self::ReadUiSurfaceSnapshot(_) => RemoteAgentOperationKind::ReadUiSurfaceSnapshot,
            Self::SetUiSurfacePinned(_) => RemoteAgentOperationKind::SetUiSurfacePinned,
            Self::ProxyMcpAppBridge(_) => RemoteAgentOperationKind::ProxyMcpAppBridge,
            Self::CatchUp(_) => RemoteAgentOperationKind::CatchUp,
            Self::GetRuntimeSnapshot(_) => RemoteAgentOperationKind::GetRuntimeSnapshot,
            Self::GetRuntimeProcessSnapshot(_) => {
                RemoteAgentOperationKind::GetRuntimeProcessSnapshot
            }
            Self::GetSessionTokenUsage(_) => RemoteAgentOperationKind::GetSessionTokenUsage,
            Self::GetSessionTurnTokenUsage(_) => RemoteAgentOperationKind::GetSessionTurnTokenUsage,
            Self::UsageStatistics(_) => RemoteAgentOperationKind::UsageStatistics,
            Self::GetSubscriptionQuota(_) => RemoteAgentOperationKind::GetSubscriptionQuota,
            Self::ListSubscriptionQuotas(_) => RemoteAgentOperationKind::ListSubscriptionQuotas,
            Self::GetRuntimeEvents(_) => RemoteAgentOperationKind::GetRuntimeEvents,
            Self::AttachRuntime(_) => RemoteAgentOperationKind::AttachRuntime,
            Self::DetachRuntime(_) => RemoteAgentOperationKind::DetachRuntime,
            Self::GetSidebarOrganization(_) => RemoteAgentOperationKind::GetSidebarOrganization,
            Self::MutateSidebarOrganization(_) => {
                RemoteAgentOperationKind::MutateSidebarOrganization
            }
            Self::ExportSessionCloneBundle(_) => RemoteAgentOperationKind::ExportSessionCloneBundle,
            Self::ImportSessionCloneBundle(_) => RemoteAgentOperationKind::ImportSessionCloneBundle,
            Self::UploadSessionCloneArtifactChunk(_) => {
                RemoteAgentOperationKind::UploadSessionCloneArtifactChunk
            }
            Self::DownloadSessionCloneArtifactChunk(_) => {
                RemoteAgentOperationKind::DownloadSessionCloneArtifactChunk
            }
            Self::GetAgentToolPreferences(_) => RemoteAgentOperationKind::GetAgentToolPreferences,
            Self::SetAgentToolEnabled(_) => RemoteAgentOperationKind::SetAgentToolEnabled,
            Self::SetTimelineDisplaySettings(_) => {
                RemoteAgentOperationKind::SetTimelineDisplaySettings
            }
            Self::SetComposerDraft(_) => RemoteAgentOperationKind::SetComposerDraft,
            Self::ScanLocalHistory(_) => RemoteAgentOperationKind::ScanLocalHistory,
            Self::ImportLocalHistory(_) => RemoteAgentOperationKind::ImportLocalHistory,
            Self::SearchSessions(_) => RemoteAgentOperationKind::SearchSessions,
            Self::StageAttachment(_) => RemoteAgentOperationKind::StageAttachment,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentToolPreferencesRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentToolPreferencesResponse {
    pub preferences: crate::AgentToolPreferences,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentToolPreferenceUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentToolPreferenceUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSetTimelineDisplaySettingsRequest {
    pub auth: RemoteAuthProof,
    pub settings: AgentTimelineDisplaySettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSetComposerDraftRequest {
    pub auth: RemoteAuthProof,
    pub session_id: VibexSessionId,
    pub draft: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentScanLocalHistoryRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentScanLocalHistoryResponse {
    pub result: crate::LocalHistoryScanResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentImportLocalHistoryRequest {
    pub auth: RemoteAuthProof,
    pub selections: Vec<crate::LocalHistorySelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentImportLocalHistoryResponse {
    pub result: crate::LocalHistoryImportResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSearchSessionsRequest {
    pub auth: RemoteAuthProof,
    pub query: String,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSessionSearchHit {
    pub session_id: VibexSessionId,
    pub sequence: i64,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSearchSessionsResponse {
    pub hits: Vec<RemoteAgentSessionSearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentStageAttachmentRequest {
    pub auth: RemoteAuthProof,
    pub upload_id: String,
    pub filename: String,
    pub mime_type: Option<String>,
    pub offset: u64,
    pub total_bytes: u64,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentStageAttachmentResponse {
    pub remote_path: String,
    pub file_uri: String,
    pub written_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteWorkbenchOperationKind {
    ListWorkspaces,
    OpenWorkspace,
    EnsureTemporarySessionRoot,
    BrowseDirectories,
    DeleteWorkspace,
    DeleteProject,
    RenameProject,
    FileListTree,
    FileRead,
    FileReadHexSlice,
    FileReadLinesWindow,
    FileSearch,
    FileWrite,
    FileWriteBytes,
    FileDelete,
    FileRename,
    FileCreateDirectory,
    FileCopy,
    FileTrash,
    FileFormat,
    GitStatus,
    GitDiff,
    GitStage,
    GitUnstage,
    GitRevert,
    GitApplyPatch,
    GitCommit,
    GitHistory,
    GitCommitDetail,
    GitBlame,
    GitBranchList,
    GitBranchCreate,
    GitBranchCheckout,
    GitBranchDelete,
    GitBranchRename,
    GitMerge,
    GitRebase,
    GitStash,
    GitStashDetail,
    GitRemoteAction,
    GitWorktreeEligibility,
    GitWorktreeSnapshot,
    GitWorktreeRenameBranch,
    GitWorktreeLifecycle,
    TerminalList,
    TerminalCreate,
    TerminalSnapshot,
    TerminalWrite,
    TerminalResize,
    TerminalKill,
    ProjectPortExportStart,
    ProjectPortExportStatus,
    ProjectPortDownloadChunk,
    ProjectPortRelease,
    BrowserRpc,
    ComputerRpc,
    OfficeRpc,
    PdfRpc,
    DataRpc,
    ArchiveRpc,
    MediaRpc,
    TerminalSwitchShell,
}

/// Starts packing a project for a Project Port (capability
/// `project_port.v1`). Gated on a `FullControl` device, which is the only
/// level holding `MutateFile` + `MutateGit`; audited per call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProjectPortExportStartRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::project_port::ProjectPortExportStartRequest,
}

/// Reads or releases a transfer the same device and grant started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProjectPortTransferRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::project_port::ProjectPortTransferRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProjectPortTransferResponse {
    pub transfer: crate::project_port::ProjectPortTransferStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProjectPortChunkRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::project_port::ProjectPortChunkRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProjectPortChunkResponse {
    pub chunk: crate::project_port::ProjectPortChunk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProjectPortReleaseResponse {
    pub released: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchListWorkspacesRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchListWorkspacesResponse {
    pub workspaces: Vec<ProjectWorkspaceSummary>,
}

/// Asks the authority to create and resolve its own temporary session root, so
/// a client without a published workspace never proposes a path that only
/// exists on the client machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchTemporarySessionRootRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchTemporarySessionRootResponse {
    pub root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchOpenWorkspaceRequest {
    pub auth: RemoteAuthProof,
    pub request: OpenWorkspaceRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchOpenWorkspaceResponse {
    pub summary: ProjectWorkspaceSummary,
}

/// Asks the authority to list a directory of its own filesystem, so a paired
/// client can pick a project directory that exists where the Agent runs
/// instead of browsing the machine in front of the user.
///
/// `path` is resolved by the authority and has to stay inside the browse roots
/// it was configured with; `None` lists the first configured root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchBrowseDirectoriesRequest {
    pub auth: RemoteAuthProof,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchBrowseDirectoriesResponse {
    pub listing: RemoteWorkspaceDirectoryListing,
}

/// One resolved directory listing on the authority host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkspaceDirectoryListing {
    /// Canonical browse roots, so the client can offer them as quick
    /// locations and stop navigation at the boundary.
    pub roots: Vec<String>,
    /// Canonical directory that produced `entries`.
    pub path: String,
    /// Canonical parent, absent when `path` is a browse root: the client
    /// cannot climb above the roots.
    pub parent: Option<String>,
    pub entries: Vec<RemoteWorkspaceDirectoryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkspaceDirectoryEntry {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchDeleteWorkspaceRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchDeleteWorkspaceResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchDeleteProjectRequest {
    pub auth: RemoteAuthProof,
    pub project_id: crate::ids::ProjectId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchDeleteProjectResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchRenameProjectRequest {
    pub auth: RemoteAuthProof,
    pub project_id: crate::ids::ProjectId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkbenchRenameProjectResponse {
    pub project: crate::workspace::ProjectRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileTreeRequest {
    pub auth: RemoteAuthProof,
    pub request: FileTreeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileTreeResponse {
    pub entries: Vec<FileTreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileReadRequest {
    pub auth: RemoteAuthProof,
    pub request: FileReadRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileReadResponse {
    pub file: FileReadResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileReadHexSliceRequest {
    pub auth: RemoteAuthProof,
    pub request: FileHexSliceRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileReadHexSliceResponse {
    pub slice: FileHexSliceResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileReadLinesWindowRequest {
    pub auth: RemoteAuthProof,
    pub request: FileLinesWindowRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileReadLinesWindowResponse {
    pub window: FileLinesWindowResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileSearchRequest {
    pub auth: RemoteAuthProof,
    pub request: FileSearchRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileSearchResponse {
    pub results: Vec<FileSearchResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileWriteRequest {
    pub auth: RemoteAuthProof,
    pub request: FileWriteRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileWriteResponse {
    pub file: FileReadResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileMutationRequest {
    pub auth: RemoteAuthProof,
    pub request: FileMutationRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileRenameResponse {
    pub entry: FileTreeEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileCreateDirectoryResponse {
    pub entry: FileTreeEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileCopyResponse {
    pub entry: FileTreeEntry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStatusRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStatusResponse {
    pub status: GitStatusSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeEligibilityRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeEligibilityResponse {
    pub eligibility: GitProjectEligibility,
}

/// Renames the branch backing a managed worktree.
///
/// The desktop sidebar renames the worktree and its Git branch together, and
/// the authority owns both, so the rename travels over Remote v2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeRenameBranchRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
    pub new_branch: String,
}

/// Managed-worktree lifecycle over Remote v2.
///
/// `expected_revision` and `idempotency_key` travel in the create payload
/// because the v2 envelope's mutation metadata is not visible to the workbench
/// dispatcher, and the authority records the same operation journal entry a
/// local create would.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeCreateRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeCreateResponse {
    pub result: crate::GitWorktreeCreateResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeReadinessRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeReadinessRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeReadinessResponse {
    pub record: crate::GitWorktreeReadinessRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeMergePlanRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeMergeRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeMergePlanResponse {
    pub plan: crate::GitWorktreeMergePlan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeMergeRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeMergeRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeConflictResolveRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeConflictResolveRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeConflictStageRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeConflictStageRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeAssistanceSessionRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeAssistanceSessionRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeOperationRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeOperationRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeOperationResponse {
    pub record: crate::GitWorktreeOperationRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeArchiveRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeArchiveRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeRestoreRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeRestoreRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeDiscardRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GitWorktreeDiscardRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreePreflightResponse {
    pub preflight: crate::GitWorktreeDestructivePreflight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeRenameBranchResponse {
    pub renamed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeSnapshotRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitWorktreeSnapshotResponse {
    pub snapshot: GitWorktreeLifecycleSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitDiffRequest {
    pub auth: RemoteAuthProof,
    pub request: GitDiffRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitDiffResponse {
    pub diff: GitDiffResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStageRequest {
    pub auth: RemoteAuthProof,
    pub request: GitStageRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStatusMutationResponse {
    pub status: GitStatusSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitCommitRequest {
    pub auth: RemoteAuthProof,
    pub request: GitCommitRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitCommitResponse {
    pub result: GitCommitResult,
    pub status_after: GitStatusSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitHistoryRequest {
    pub auth: RemoteAuthProof,
    pub request: GitHistoryRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitHistoryResponse {
    pub history: GitHistoryResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitCommitDetailRequest {
    pub auth: RemoteAuthProof,
    pub request: GitCommitDetailRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitCommitDetailResponse {
    pub detail: GitCommitDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBlameRequest {
    pub auth: RemoteAuthProof,
    pub request: GitBlameRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBlameResponse {
    pub blame: GitBlameResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBranchListRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBranchListResponse {
    pub branches: GitBranchListResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBranchCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: GitBranchCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBranchCheckoutRequest {
    pub auth: RemoteAuthProof,
    pub request: GitBranchCheckoutRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitApplyPatchRequest {
    pub auth: RemoteAuthProof,
    pub request: GitApplyPatchRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBranchDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: GitBranchDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitBranchRenameRequest {
    pub auth: RemoteAuthProof,
    pub request: GitBranchRenameRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileWriteBytesRequest {
    pub auth: RemoteAuthProof,
    pub request: FileWriteBytesRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileWriteBytesResponse {
    pub result: FileWriteBytesResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitMergeRequest {
    pub auth: RemoteAuthProof,
    pub request: GitMergeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitMergeResponse {
    pub result: GitMergeResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitRebaseRequest {
    pub auth: RemoteAuthProof,
    pub request: GitRebaseRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitRebaseResponse {
    pub result: GitRebaseResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStashRequest {
    pub auth: RemoteAuthProof,
    pub request: GitStashRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStashResponse {
    pub result: GitStashResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStashDetailRequest {
    pub auth: RemoteAuthProof,
    pub request: GitStashDetailRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitStashDetailResponse {
    pub detail: GitStashDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitRemoteActionRequest {
    pub auth: RemoteAuthProof,
    pub request: GitRemoteActionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteGitRemoteActionResponse {
    pub result: GitRemoteActionResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalListRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalListResponse {
    pub terminals: Vec<TerminalSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: TerminalCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalCreateResponse {
    pub terminal: TerminalSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalSnapshotRequest {
    pub auth: RemoteAuthProof,
    pub terminal_id: TerminalId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalSnapshotResponse {
    pub snapshot: TerminalSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalWriteRequest {
    pub auth: RemoteAuthProof,
    pub request: TerminalWriteRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalWriteResponse {
    pub written: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalResizeRequest {
    pub auth: RemoteAuthProof,
    pub request: TerminalResizeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalResizeResponse {
    pub terminal: TerminalSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalKillRequest {
    pub auth: RemoteAuthProof,
    pub terminal_id: TerminalId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalKillResponse {
    pub terminal: TerminalSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalSwitchShellRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::TerminalSwitchShellRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTerminalSwitchShellResponse {
    pub terminal: TerminalSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileTrashRequest {
    pub auth: RemoteAuthProof,
    pub workspace_id: crate::ids::WorkspaceId,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileTrashResponse {
    pub trashed_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFormatRequest {
    pub workspace_id: crate::ids::WorkspaceId,
    pub path: String,
    pub language: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFormatResponse {
    pub formatted: String,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileFormatRequest {
    pub auth: RemoteAuthProof,
    pub request: FileFormatRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileFormatResponse {
    pub result: FileFormatResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteWorkbenchRequest {
    ListWorkspaces(RemoteWorkbenchListWorkspacesRequest),
    OpenWorkspace(RemoteWorkbenchOpenWorkspaceRequest),
    EnsureTemporarySessionRoot(RemoteWorkbenchTemporarySessionRootRequest),
    BrowseDirectories(RemoteWorkbenchBrowseDirectoriesRequest),
    DeleteWorkspace(RemoteWorkbenchDeleteWorkspaceRequest),
    DeleteProject(RemoteWorkbenchDeleteProjectRequest),
    RenameProject(RemoteWorkbenchRenameProjectRequest),
    FileListTree(RemoteFileTreeRequest),
    FileRead(RemoteFileReadRequest),
    FileReadHexSlice(RemoteFileReadHexSliceRequest),
    FileReadLinesWindow(RemoteFileReadLinesWindowRequest),
    FileSearch(RemoteFileSearchRequest),
    FileWrite(RemoteFileWriteRequest),
    FileWriteBytes(RemoteFileWriteBytesRequest),
    FileDelete(RemoteFileMutationRequest),
    FileRename(RemoteFileMutationRequest),
    FileCreateDirectory(RemoteFileMutationRequest),
    FileCopy(RemoteFileMutationRequest),
    FileTrash(RemoteFileTrashRequest),
    FileFormat(RemoteFileFormatRequest),
    GitStatus(RemoteGitStatusRequest),
    GitDiff(RemoteGitDiffRequest),
    GitStage(RemoteGitStageRequest),
    GitUnstage(RemoteGitStageRequest),
    GitRevert(RemoteGitStageRequest),
    GitApplyPatch(RemoteGitApplyPatchRequest),
    GitCommit(RemoteGitCommitRequest),
    GitHistory(RemoteGitHistoryRequest),
    GitCommitDetail(RemoteGitCommitDetailRequest),
    GitBlame(RemoteGitBlameRequest),
    GitBranchList(RemoteGitBranchListRequest),
    GitBranchCreate(RemoteGitBranchCreateRequest),
    GitBranchCheckout(RemoteGitBranchCheckoutRequest),
    GitBranchDelete(RemoteGitBranchDeleteRequest),
    GitBranchRename(RemoteGitBranchRenameRequest),
    GitMerge(RemoteGitMergeRequest),
    GitRebase(RemoteGitRebaseRequest),
    GitStash(RemoteGitStashRequest),
    GitStashDetail(RemoteGitStashDetailRequest),
    GitRemoteAction(RemoteGitRemoteActionRequest),
    GitWorktreeEligibility(RemoteGitWorktreeEligibilityRequest),
    GitWorktreeSnapshot(RemoteGitWorktreeSnapshotRequest),
    GitWorktreeRenameBranch(RemoteGitWorktreeRenameBranchRequest),
    GitWorktreeCreate(RemoteGitWorktreeCreateRequest),
    GitWorktreeSetReadiness(RemoteGitWorktreeReadinessRequest),
    GitWorktreeMergePlan(RemoteGitWorktreeMergePlanRequest),
    GitWorktreeMerge(RemoteGitWorktreeMergeRequest),
    GitWorktreeResolveConflict(RemoteGitWorktreeConflictResolveRequest),
    GitWorktreeStageConflicts(RemoteGitWorktreeConflictStageRequest),
    GitWorktreeBindAssistanceSession(RemoteGitWorktreeAssistanceSessionRequest),
    GitWorktreeContinueMerge(RemoteGitWorktreeOperationRequest),
    GitWorktreeAbortMerge(RemoteGitWorktreeOperationRequest),
    GitWorktreeArchivePreflight(RemoteGitWorktreeArchiveRequest),
    GitWorktreeArchive(RemoteGitWorktreeArchiveRequest),
    GitWorktreeRestorePreflight(RemoteGitWorktreeRestoreRequest),
    GitWorktreeRestore(RemoteGitWorktreeRestoreRequest),
    GitWorktreeDiscardPreflight(RemoteGitWorktreeDiscardRequest),
    GitWorktreeDiscard(RemoteGitWorktreeDiscardRequest),
    TerminalList(RemoteTerminalListRequest),
    TerminalCreate(RemoteTerminalCreateRequest),
    TerminalSnapshot(RemoteTerminalSnapshotRequest),
    TerminalWrite(RemoteTerminalWriteRequest),
    TerminalResize(RemoteTerminalResizeRequest),
    TerminalSwitchShell(RemoteTerminalSwitchShellRequest),
    TerminalKill(RemoteTerminalKillRequest),
    ProjectPortExportStart(RemoteProjectPortExportStartRequest),
    ProjectPortExportStatus(RemoteProjectPortTransferRequest),
    ProjectPortDownloadChunk(RemoteProjectPortChunkRequest),
    ProjectPortRelease(RemoteProjectPortTransferRequest),
    BrowserRpc(crate::browser::RemoteBrowserRpcRequest),
    ComputerRpc(crate::computer::RemoteComputerRpcRequest),
    OfficeRpc(crate::office::RemoteOfficeRpcRequest),
    PdfRpc(crate::pdf::RemotePdfRpcRequest),
    DataRpc(crate::data::RemoteDataRpcRequest),
    ArchiveRpc(crate::archive::RemoteArchiveRpcRequest),
    MediaRpc(crate::media::RemoteMediaRpcRequest),
}

impl RemoteWorkbenchRequest {
    /// Whether the request only reads, so cancelling it part-way leaves
    /// nothing behind. The Remote gateway cancels only these when an RPC
    /// times out or its connection closes; every other request runs to
    /// completion. The match is exhaustive so a new request has to be
    /// classified here. When unsure, a request is not read-only: finishing it
    /// costs a worker, cutting it short could apply half a change.
    pub const fn is_read_only(&self) -> bool {
        match self {
            Self::ListWorkspaces(_)
            | Self::BrowseDirectories(_)
            | Self::FileListTree(_)
            | Self::FileRead(_)
            | Self::FileReadHexSlice(_)
            | Self::FileReadLinesWindow(_)
            | Self::FileSearch(_)
            | Self::FileFormat(_)
            | Self::GitStatus(_)
            | Self::GitDiff(_)
            | Self::GitHistory(_)
            | Self::GitCommitDetail(_)
            | Self::GitStashDetail(_)
            | Self::GitBlame(_)
            | Self::GitBranchList(_)
            | Self::GitWorktreeEligibility(_)
            | Self::GitWorktreeSnapshot(_)
            | Self::GitWorktreeMergePlan(_)
            | Self::GitWorktreeArchivePreflight(_)
            | Self::GitWorktreeRestorePreflight(_)
            | Self::GitWorktreeDiscardPreflight(_)
            | Self::TerminalList(_)
            | Self::TerminalSnapshot(_)
            // Both only read staged bytes; reading refreshes the transfer's
            // idle lease, which cancelling part-way cannot leave half done.
            | Self::ProjectPortExportStatus(_)
            | Self::ProjectPortDownloadChunk(_) => true,
            Self::GitStash(request) => matches!(request.request.action, GitStashAction::List),
            Self::BrowserRpc(request) => request.action.is_read_only(),
            Self::ComputerRpc(request) => request.action.is_read_only(),
            Self::OfficeRpc(request) => request.action.is_read_only(),
            Self::PdfRpc(request) => request.action.is_read_only(),
            Self::DataRpc(request) => request.action.is_read_only(),
            Self::ArchiveRpc(request) => request.action.is_read_only(),
            Self::MediaRpc(request) => request.action.is_read_only(),
            Self::OpenWorkspace(_)
            | Self::EnsureTemporarySessionRoot(_)
            | Self::DeleteWorkspace(_)
            | Self::DeleteProject(_)
            | Self::RenameProject(_)
            | Self::FileWrite(_)
            | Self::FileWriteBytes(_)
            | Self::FileDelete(_)
            | Self::FileRename(_)
            | Self::FileCreateDirectory(_)
            | Self::FileCopy(_)
            | Self::FileTrash(_)
            | Self::GitStage(_)
            | Self::GitUnstage(_)
            | Self::GitRevert(_)
            | Self::GitApplyPatch(_)
            | Self::GitCommit(_)
            | Self::GitBranchCreate(_)
            | Self::GitBranchCheckout(_)
            | Self::GitBranchDelete(_)
            | Self::GitBranchRename(_)
            | Self::GitMerge(_)
            | Self::GitRebase(_)
            | Self::GitRemoteAction(_)
            | Self::GitWorktreeRenameBranch(_)
            | Self::GitWorktreeCreate(_)
            | Self::GitWorktreeSetReadiness(_)
            | Self::GitWorktreeMerge(_)
            | Self::GitWorktreeResolveConflict(_)
            | Self::GitWorktreeStageConflicts(_)
            | Self::GitWorktreeBindAssistanceSession(_)
            | Self::GitWorktreeContinueMerge(_)
            | Self::GitWorktreeAbortMerge(_)
            | Self::GitWorktreeArchive(_)
            | Self::GitWorktreeRestore(_)
            | Self::GitWorktreeDiscard(_)
            | Self::TerminalCreate(_)
            | Self::TerminalWrite(_)
            | Self::TerminalResize(_)
            | Self::TerminalSwitchShell(_)
            | Self::TerminalKill(_)
            // Starting an export creates staged state on the source; releasing
            // one deletes it.
            | Self::ProjectPortExportStart(_)
            | Self::ProjectPortRelease(_) => false,
        }
    }

    pub const fn operation_kind(&self) -> RemoteWorkbenchOperationKind {
        match self {
            Self::ListWorkspaces(_) => RemoteWorkbenchOperationKind::ListWorkspaces,
            Self::OpenWorkspace(_) => RemoteWorkbenchOperationKind::OpenWorkspace,
            Self::EnsureTemporarySessionRoot(_) => {
                RemoteWorkbenchOperationKind::EnsureTemporarySessionRoot
            }
            Self::BrowseDirectories(_) => RemoteWorkbenchOperationKind::BrowseDirectories,
            Self::DeleteWorkspace(_) => RemoteWorkbenchOperationKind::DeleteWorkspace,
            Self::DeleteProject(_) => RemoteWorkbenchOperationKind::DeleteProject,
            Self::RenameProject(_) => RemoteWorkbenchOperationKind::RenameProject,
            Self::FileListTree(_) => RemoteWorkbenchOperationKind::FileListTree,
            Self::FileRead(_) => RemoteWorkbenchOperationKind::FileRead,
            Self::FileReadHexSlice(_) => RemoteWorkbenchOperationKind::FileReadHexSlice,
            Self::FileReadLinesWindow(_) => RemoteWorkbenchOperationKind::FileReadLinesWindow,
            Self::FileSearch(_) => RemoteWorkbenchOperationKind::FileSearch,
            Self::FileWrite(_) => RemoteWorkbenchOperationKind::FileWrite,
            Self::FileWriteBytes(_) => RemoteWorkbenchOperationKind::FileWriteBytes,
            Self::FileDelete(_) => RemoteWorkbenchOperationKind::FileDelete,
            Self::FileRename(_) => RemoteWorkbenchOperationKind::FileRename,
            Self::FileCreateDirectory(_) => RemoteWorkbenchOperationKind::FileCreateDirectory,
            Self::FileCopy(_) => RemoteWorkbenchOperationKind::FileCopy,
            Self::FileTrash(_) => RemoteWorkbenchOperationKind::FileTrash,
            Self::FileFormat(_) => RemoteWorkbenchOperationKind::FileFormat,
            Self::GitStatus(_) => RemoteWorkbenchOperationKind::GitStatus,
            Self::GitDiff(_) => RemoteWorkbenchOperationKind::GitDiff,
            Self::GitStage(_) => RemoteWorkbenchOperationKind::GitStage,
            Self::GitUnstage(_) => RemoteWorkbenchOperationKind::GitUnstage,
            Self::GitRevert(_) => RemoteWorkbenchOperationKind::GitRevert,
            Self::GitApplyPatch(_) => RemoteWorkbenchOperationKind::GitApplyPatch,
            Self::GitCommit(_) => RemoteWorkbenchOperationKind::GitCommit,
            Self::GitHistory(_) => RemoteWorkbenchOperationKind::GitHistory,
            Self::GitCommitDetail(_) => RemoteWorkbenchOperationKind::GitCommitDetail,
            Self::GitBlame(_) => RemoteWorkbenchOperationKind::GitBlame,
            Self::GitBranchList(_) => RemoteWorkbenchOperationKind::GitBranchList,
            Self::GitBranchCreate(_) => RemoteWorkbenchOperationKind::GitBranchCreate,
            Self::GitBranchCheckout(_) => RemoteWorkbenchOperationKind::GitBranchCheckout,
            Self::GitBranchDelete(_) => RemoteWorkbenchOperationKind::GitBranchDelete,
            Self::GitBranchRename(_) => RemoteWorkbenchOperationKind::GitBranchRename,
            Self::GitMerge(_) => RemoteWorkbenchOperationKind::GitMerge,
            Self::GitRebase(_) => RemoteWorkbenchOperationKind::GitRebase,
            Self::GitStash(_) => RemoteWorkbenchOperationKind::GitStash,
            Self::GitStashDetail(_) => RemoteWorkbenchOperationKind::GitStashDetail,
            Self::GitRemoteAction(_) => RemoteWorkbenchOperationKind::GitRemoteAction,
            Self::GitWorktreeEligibility(_) => RemoteWorkbenchOperationKind::GitWorktreeEligibility,
            Self::GitWorktreeSnapshot(_) => RemoteWorkbenchOperationKind::GitWorktreeSnapshot,
            Self::GitWorktreeRenameBranch(_) => {
                RemoteWorkbenchOperationKind::GitWorktreeRenameBranch
            }
            Self::GitWorktreeCreate(_)
            | Self::GitWorktreeSetReadiness(_)
            | Self::GitWorktreeMergePlan(_)
            | Self::GitWorktreeMerge(_)
            | Self::GitWorktreeResolveConflict(_)
            | Self::GitWorktreeStageConflicts(_)
            | Self::GitWorktreeBindAssistanceSession(_)
            | Self::GitWorktreeContinueMerge(_)
            | Self::GitWorktreeAbortMerge(_)
            | Self::GitWorktreeArchivePreflight(_)
            | Self::GitWorktreeArchive(_)
            | Self::GitWorktreeRestorePreflight(_)
            | Self::GitWorktreeRestore(_)
            | Self::GitWorktreeDiscardPreflight(_)
            | Self::GitWorktreeDiscard(_) => RemoteWorkbenchOperationKind::GitWorktreeLifecycle,
            Self::TerminalList(_) => RemoteWorkbenchOperationKind::TerminalList,
            Self::TerminalCreate(_) => RemoteWorkbenchOperationKind::TerminalCreate,
            Self::TerminalSnapshot(_) => RemoteWorkbenchOperationKind::TerminalSnapshot,
            Self::TerminalWrite(_) => RemoteWorkbenchOperationKind::TerminalWrite,
            Self::TerminalResize(_) => RemoteWorkbenchOperationKind::TerminalResize,
            Self::TerminalSwitchShell(_) => RemoteWorkbenchOperationKind::TerminalSwitchShell,
            Self::TerminalKill(_) => RemoteWorkbenchOperationKind::TerminalKill,
            Self::ProjectPortExportStart(_) => RemoteWorkbenchOperationKind::ProjectPortExportStart,
            Self::ProjectPortExportStatus(_) => {
                RemoteWorkbenchOperationKind::ProjectPortExportStatus
            }
            Self::ProjectPortDownloadChunk(_) => {
                RemoteWorkbenchOperationKind::ProjectPortDownloadChunk
            }
            Self::ProjectPortRelease(_) => RemoteWorkbenchOperationKind::ProjectPortRelease,
            Self::BrowserRpc(_) => RemoteWorkbenchOperationKind::BrowserRpc,
            Self::ComputerRpc(_) => RemoteWorkbenchOperationKind::ComputerRpc,
            Self::OfficeRpc(_) => RemoteWorkbenchOperationKind::OfficeRpc,
            Self::PdfRpc(_) => RemoteWorkbenchOperationKind::PdfRpc,
            Self::DataRpc(_) => RemoteWorkbenchOperationKind::DataRpc,
            Self::ArchiveRpc(_) => RemoteWorkbenchOperationKind::ArchiveRpc,
            Self::MediaRpc(_) => RemoteWorkbenchOperationKind::MediaRpc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteProviderOperationKind {
    ListAgentSummaries,
    ListProfiles,
    PreviewInjection,
    ProjectionCapability,
    ProjectionPreview,
    StartRuntimeProbe,
    GetRuntimeProbe,
    ListRuntimeProbes,
    CancelRuntimeProbe,
    ListHealthSummaries,
    RunHealthProbes,
    ListUsageSummaries,
    ListFailoverRecommendations,
    ListAgents,
    UpdateAgentConfig,
    RefreshAgentSnapshot,
    ProbeAgentRuntimeOptions,
    DiscoverOwnedModelCatalog,
    InstallManagedAgent,
    RollbackManagedAgent,
    CheckManagedAgentUpdate,
    UninstallManagedAgent,
    DeleteAgentAuthCatalog,
    CreateCustomAgent,
    DeleteCustomAgent,
    ListModelProviderProfiles,
    CreateModelProviderProfile,
    UpdateModelProviderProfile,
    ListAgentRuntimeProfiles,
    CreateAgentRuntimeProfile,
    UpdateAgentRuntimeProfile,
    ListAgentModelProviderBindings,
    CreateAgentModelProviderBinding,
    UpdateAgentModelProviderBinding,
    MutateProviderCredentialSecret,
    GetProviderCredentialSecret,
    SetAgentModelProviderDefault,
    GetAgentModelSourceDefault,
    SetAgentModelSourceDefault,
    ClearAgentModelSourceDefault,
    FetchModelProviderProfileModels,
    TestModelProviderProfile,
    TestModelProviderCredential,
    DeleteAgentModelProviderProfile,
    BindAgentModelProvider,
    CreateAgentModelProviderProfile,
    UpdateAgentModelProviderProfile,
    MutateAgentModelProviderProfileSecret,
    GetAgentModelProviderProfileSecret,
    GetAgentModelProviderDisplayOrder,
    SetAgentModelProviderDisplayOrder,
    TestAgentModelProviderProfile,
    FetchAgentModelProviderProfileModels,
    FetchAgentModelProviderDraftModels,
    ModelCapabilitySuggestion,
    CatalogOfferedModels,
    ModelCanonicalIds,
    ModelGatewaySnapshot,
    UpdateModelGatewaySettings,
    AddModelProviderCredential,
    RemoveModelProviderCredential,
    SetModelGatewayEnabled,
    SetModelGatewayAgent,
    ListModelGatewayRequests,
    AnswerModelGatewayFailover,
    ClearModelGatewayRequests,
    ListCapabilitySummaries,
    RunCapabilityProbes,
    ListMcpServers,
    CreateMcpServer,
    UpdateMcpServer,
    DeleteMcpServer,
    SetMcpServerAgentMatrix,
    ListMcpServerAgentMatrix,
    DiscoverMcpSources,
    ImportMcpServers,
    ValidateMcpServer,
    ManagementSnapshot,
    RefreshDetectedAgentVersions,
    ListAgentCatalog,
    ListAcpCatalogPresets,
    GetAcpProfileConfig,
    UpdateAcpProfileConfig,
    PreviewNativeImport,
    CreateProfileFromImport,
    PreviewNativeExport,
    ApplyNativeExport,
    RollbackNativeExport,
    ListNativeExports,
    SkillList,
    SkillCreate,
    SkillUpdate,
    SkillDelete,
    SkillAgentMatrixSet,
    SkillAgentMatrixList,
    SkillDiscover,
    SkillImport,
    SkillValidate,
    McpMarketSearch,
    McpMarketIcon,
    MarketAsset,
    McpMarketInstall,
    SkillMarketSearch,
    SkillMarketSummary,
    SkillMarketDocument,
    SkillMarketInstall,
    PromptList,
    PromptCreate,
    PromptUpdate,
    PromptDelete,
    PromptValidate,
    PromptRecordUsage,
    HookList,
    HookCreate,
    HookUpdate,
    HookDelete,
    HookPreviewInstall,
    OperatorStatus,
    UpdateOperatorConfig,
    ListOperatorPrincipals,
    IssueOperatorToken,
    RotateOperatorToken,
    UpdateOperatorPrincipal,
    RevokeOperatorPrincipal,
    DeleteOperatorPrincipal,
    RevealOperatorTokenSecret,
    ListOperatorAudit,
    DeleteModelProviderProfile,
    ModelGatewayInflight,
    ListModelRoutes,
    ListAllAgentModelRouteBindings,
    CreateModelRoute,
    UpdateModelRoute,
    DeleteModelRoute,
    BindAgentModelRoute,
    UnbindAgentModelRoute,
    SetAgentDefaultModelRoute,
    ModelCatalogStatus,
    RefreshModelCatalog,
    TestModelProviderProxy,
    ProbeModelProviderEndpoints,
    GetAgentModelProviderProfileDetail,
    HelperComplete,
    SpeechStatus,
    PrepareSpeech,
    TranscribeAudio,
    RelayStatus,
    ListImChannels,
    CreateImChannel,
    SetImChannelEnabled,
    SetImChannelBotToken,
    SetImChannelAppSecret,
    DeleteImChannel,
    SetImChannelDefaultSession,
    SetImChannelEventFilter,
    SetImChannelLocale,
    TestImChannel,
    CreateImPairingCode,
    ListImPrincipals,
    RevokeImPrincipal,
    ListImBindings,
    RevokeImBinding,
    ListComputeWorkers,
    ListComputeJobs,
    SetComputeWorkerEnabled,
    CancelComputeJob,
    CreateComputeWorkerPairingCode,
    GetStorageUsage,
    ClearStorage,
    GetNetworkProxy,
    SetNetworkProxy,
    TestNetworkProxy,
    GetAgentUpdateSnapshot,
    GetAgentUpdateSettings,
    SetAgentUpdateSettings,
    CheckAllAgentUpdates,
    UpdateAllAgents,
    UpdateAgent,
    RollbackAgent,
    SkipAgentVersion,
    CancelPendingAgentUpdate,
    DismissCompletedAgentUpdates,
}

/// Redacted Agent configuration state for remote management surfaces. Command
/// lines, environment values, native paths, parameters, and diagnostics are
/// intentionally absent from this wire type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentConfigSummary {
    pub id: AgentId,
    pub label: String,
    pub enabled: bool,
    pub installed: bool,
    pub configured: bool,
    pub config_status: AgentConfigStatus,
    pub runtime_status: AgentRuntimeStatus,
    pub model_count: usize,
    pub updated_at_ms: Option<i64>,
}

impl From<&AgentSnapshotEntry> for RemoteAgentConfigSummary {
    fn from(agent: &AgentSnapshotEntry) -> Self {
        Self {
            id: agent.id.clone(),
            label: agent.label.clone(),
            enabled: agent.enabled,
            installed: agent.installed,
            configured: agent.configured,
            config_status: agent.config_status,
            runtime_status: agent.runtime_status,
            model_count: agent.models.len(),
            updated_at_ms: agent.updated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentConfigSummaryListRequest {
    pub auth: RemoteAuthProof,
    pub include_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentConfigSummaryListResponse {
    pub agents: Vec<RemoteAgentConfigSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderProfileListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderProfileListResponse {
    pub profiles: Vec<ProviderProfileSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderInjectionPreviewRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderInjectionPreviewRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderInjectionPreviewResponse {
    pub preview: ProviderInjectionPreview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProjectionCapabilityRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentProviderProjectionCapabilityRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProjectionCapabilityResponse {
    pub capability: AgentProviderProjectionCapability,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProjectionPreviewRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentProviderProjectionPreviewRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProjectionPreviewResponse {
    pub preview: AgentProviderProjectionPreview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeStartRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentRuntimeProbeStartRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeStartResponse {
    pub probe: AgentRuntimeProbeRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeGetRequest {
    pub auth: RemoteAuthProof,
    pub probe_id: AgentRuntimeProbeId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeGetResponse {
    pub probe: Option<AgentRuntimeProbeRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeListRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentRuntimeProbeListRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeListResponse {
    pub probes: Vec<AgentRuntimeProbeRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeCancelRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentRuntimeProbeCancelRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProbeCancelResponse {
    pub probe: AgentRuntimeProbeRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHealthSummaryListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHealthSummaryListResponse {
    pub summaries: Vec<ProviderHealthSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRunHealthProbesRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderRunHealthProbesRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRunHealthProbesResponse {
    pub result: ProviderRunHealthProbesResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderUsageSummaryListRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderUsageListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderUsageSummaryListResponse {
    pub summaries: Vec<ProviderUsageSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderFailoverRecommendationListRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderFailoverRecommendationRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderFailoverRecommendationListResponse {
    pub recommendations: Vec<ProviderFailoverRecommendation>,
}

/// Full Agent snapshot list for remote management surfaces. Environment
/// values are blanked, and native configuration paths and diagnostics are
/// dropped before the entries leave the runtime; see
/// [`redact_agent_snapshot_for_remote`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRefreshAgentSnapshotRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentRefreshSnapshotRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRefreshAgentSnapshotResponse {
    pub response: AgentRefreshSnapshotResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProbeRuntimeOptionsRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentRuntimeOptionProbeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProbeRuntimeOptionsResponse {
    pub result: AgentRuntimeOptionProbeResult,
}

/// Discovers the model catalogue an Agent's own CLI advertises.
///
/// The Agent bridge runs on the authority, so the client asks it for the list
/// instead of launching a local process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentOwnedModelCatalogRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
    pub provider_profile_id: crate::ProviderProfileId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentOwnedModelCatalogResponse {
    pub models: Vec<crate::ProviderConfiguredModel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentInstallManagedAgentRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentInstallManagedAgentResponse {
    pub state: AgentManagedInstallState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRollbackManagedAgentRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRollbackManagedAgentResponse {
    pub state: AgentManagedInstallState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCheckManagedAgentUpdateRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCheckManagedAgentUpdateResponse {
    pub state: AgentManagedInstallState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUninstallManagedAgentRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUninstallManagedAgentResponse {
    pub state: AgentManagedInstallState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDeleteAgentAuthCatalogRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDeleteAgentAuthCatalogResponse {
    pub deleted: bool,
}

/// Updates an Agent's workspace membership, enabled flag, or overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateConfigRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentUpdateConfigRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateConfigResponse {
    pub agent: AgentSnapshotEntry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentListRequest {
    pub auth: RemoteAuthProof,
    pub include_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentListResponse {
    pub agents: Vec<crate::AgentSnapshotEntry>,
}

/// Strips host-private Agent configuration before an entry is sent to a paired
/// device: environment values are replaced by empty strings (keys remain so a
/// client can show which variables exist), native config paths and diagnostics
/// are removed. Command lines stay because custom Agent editing needs them.
pub fn redact_agent_snapshot_for_remote(
    mut entry: crate::AgentSnapshotEntry,
) -> crate::AgentSnapshotEntry {
    fn redact_path_basename(path: &mut String) {
        if let Some(name) = path.rsplit(['/', '\\']).next()
            && !name.is_empty()
        {
            *path = name.to_string();
        }
    }

    for value in entry.env.values_mut() {
        value.clear();
    }
    entry.native_config_paths.clear();
    entry.diagnostics.clear();
    if let Some(origin) = entry.resolved_origin.as_mut() {
        match origin {
            crate::ResolvedAgentProgramOrigin::UserCli { binary_path, .. }
            | crate::ResolvedAgentProgramOrigin::ManagedCopy { binary_path, .. } => {
                redact_path_basename(binary_path);
            }
            crate::ResolvedAgentProgramOrigin::UserCliWithManagedAdapter {
                cli_path,
                adapter_path,
                ..
            } => {
                redact_path_basename(cli_path);
                redact_path_basename(adapter_path);
            }
            crate::ResolvedAgentProgramOrigin::Custom { command } => {
                redact_path_basename(command);
            }
            crate::ResolvedAgentProgramOrigin::Unavailable { .. } => {}
        }
    }
    entry
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCustomAgentCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::CustomAgentCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCustomAgentCreateResponse {
    pub agent: crate::AgentSnapshotEntry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCustomAgentDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::CustomAgentDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCustomAgentDeleteResponse {
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileListResponse {
    pub profiles: Vec<crate::ModelProviderProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderProfileCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderProfileUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelCapabilitySuggestionRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelCapabilitySuggestionRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelCapabilitySuggestionResponse {
    pub suggestion: Option<crate::GatewayCapabilitySuggestion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCatalogOfferedModelsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::CatalogOfferedModelsRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCatalogOfferedModelsResponse {
    pub models: Vec<crate::CatalogOfferedModel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelCanonicalIdsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelCanonicalIdsRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelCanonicalIdsResponse {
    pub models: Vec<crate::ModelCanonicalId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewaySnapshotRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewaySnapshotResponse {
    pub snapshot: crate::GatewaySnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewaySettingsUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GatewaySettingsUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAddModelProviderCredentialRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AddModelProviderCredentialRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRemoveModelProviderCredentialRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::RemoveModelProviderCredentialRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayEnabledRequest {
    pub auth: RemoteAuthProof,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayAgentUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::GatewayAgentUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayRequestListRequest {
    pub auth: RemoteAuthProof,
    #[serde(default)]
    pub query: crate::GatewayRequestQuery,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayRequestListResponse {
    pub requests: Vec<crate::GatewayRequestSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayClearRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayClearResponse {
    pub cleared: usize,
}

/// Answers a failover prompt the gateway is holding a request on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayFailoverAnswerRequest {
    pub auth: RemoteAuthProof,
    pub prompt_id: crate::RequestId,
    pub answer: crate::GatewayFailoverAnswer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayFailoverAnswerResponse {
    /// False when the prompt's window closed before the answer arrived, which
    /// is a settled prompt rather than a failed call.
    pub answered: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileResponse {
    pub profile: crate::ModelProviderProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProfileListRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProfileListResponse {
    pub profiles: Vec<crate::AgentRuntimeProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProfileCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentRuntimeProfileCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProfileUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentRuntimeProfileUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRuntimeProfileResponse {
    pub profile: crate::AgentRuntimeProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindingListRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderBindingListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindingListResponse {
    pub bindings: Vec<crate::AgentModelProviderBinding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindingCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderBindingCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindingUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderBindingUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindingResponse {
    pub binding: crate::AgentModelProviderBinding,
}

/// Carries a Secret value to the authoritative runtime. The transport is
/// always E2EE or TLS, `Debug` never prints the value, and the runtime stores
/// it in its own secret store before answering with the redacted profile.
/// This is the only wire type that may contain a Secret value; it is never
/// persisted, logged, or echoed back.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCredentialSecretMutationRequest {
    pub auth: RemoteAuthProof,
    pub model_provider_profile_id: crate::ModelProviderProfileId,
    pub credential_id: RequestId,
    pub touched: bool,
    pub clear: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl RemoteProviderCredentialSecretMutationRequest {
    pub fn from_request(
        auth: RemoteAuthProof,
        request: crate::ProviderCredentialSecretMutationRequest,
    ) -> Self {
        Self {
            auth,
            model_provider_profile_id: request.model_provider_profile_id,
            credential_id: request.credential_id,
            touched: request.touched,
            clear: request.clear,
            value: request.value,
        }
    }

    pub fn into_request(
        self,
    ) -> (
        RemoteAuthProof,
        crate::ProviderCredentialSecretMutationRequest,
    ) {
        (
            self.auth,
            crate::ProviderCredentialSecretMutationRequest {
                model_provider_profile_id: self.model_provider_profile_id,
                credential_id: self.credential_id,
                touched: self.touched,
                clear: self.clear,
                value: self.value,
            },
        )
    }
}

impl fmt::Debug for RemoteProviderCredentialSecretMutationRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteProviderCredentialSecretMutationRequest")
            .field("auth", &self.auth)
            .field("model_provider_profile_id", &self.model_provider_profile_id)
            .field("credential_id", &self.credential_id)
            .field("touched", &self.touched)
            .field("clear", &self.clear)
            .field("value", &self.value.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

/// Reads one shared Provider credential's stored Secret back for an explicit
/// reveal. `Debug` never prints the value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCredentialSecretGetRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderCredentialSecretRequest,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCredentialSecretGetResponse {
    pub response: crate::ModelProviderCredentialSecretResponse,
}

impl fmt::Debug for RemoteProviderCredentialSecretGetRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteProviderCredentialSecretGetRequest")
            .field("auth", &self.auth)
            .field("request", &self.request)
            .finish()
    }
}

impl fmt::Debug for RemoteProviderCredentialSecretGetResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteProviderCredentialSecretGetResponse")
            .field("response", &self.response)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDefaultRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderSetDefaultRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillListResponse {
    pub skills: Vec<Skill>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillCreateResponse {
    pub skill: Skill,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillUpdateResponse {
    pub skill: Skill,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillAgentMatrixSetRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillSetAgentMatrixRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillAgentMatrixSetResponse {
    pub skill: Skill,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillAgentMatrixListRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillAgentMatrixListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillAgentMatrixListResponse {
    pub matrix: Vec<SkillAgentMatrix>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillDiscoverRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillDiscoverRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillDiscoverResponse {
    pub discovery: SkillDiscoveryResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillImportRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillImportRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillImportResponse {
    pub result: SkillImportResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillValidateRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillValidateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillValidateResponse {
    pub result: SkillValidationResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMarketSearchRequest {
    pub auth: RemoteAuthProof,
    pub request: McpMarketSearchRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMarketSearchResponse {
    pub result: McpMarketSearchResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMarketIconRequest {
    pub auth: RemoteAuthProof,
    pub entry_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMarketIconResponse {
    pub result: McpMarketIcon,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMarketInstallRequest {
    pub auth: RemoteAuthProof,
    pub request: McpMarketInstallRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMarketInstallResponse {
    pub result: McpMarketInstallResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketSearchRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillMarketSearchRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketSearchResponse {
    pub result: SkillMarketSearchResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketDocumentRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillMarketDocumentRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketDocumentResponse {
    pub document: SkillMarketDocument,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMarketAssetRequest {
    pub auth: RemoteAuthProof,
    pub icon_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMarketAssetResponse {
    pub result: MarketIcon,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketSummaryRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillMarketSummaryRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketSummaryResponse {
    pub result: SkillMarketSummaryResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketInstallRequest {
    pub auth: RemoteAuthProof,
    pub request: SkillMarketInstallRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderSkillMarketInstallResponse {
    pub result: SkillMarketInstallResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptListResponse {
    pub prompts: Vec<Prompt>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: PromptCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptCreateResponse {
    pub prompt: Prompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: PromptUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptUpdateResponse {
    pub prompt: Prompt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: PromptDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptValidateRequest {
    pub auth: RemoteAuthProof,
    pub request: PromptValidateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptValidateResponse {
    pub result: PromptValidationResult,
}

/// Reports one composer quick-phrase insertion to the authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptRecordUsageRequest {
    pub auth: RemoteAuthProof,
    pub request: PromptUsageRecordRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPromptRecordUsageResponse {
    pub usage: PromptUsage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookListResponse {
    pub hooks: Vec<Hook>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: HookCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookCreateResponse {
    pub hook: Hook,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: HookUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookUpdateResponse {
    pub hook: Hook,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: HookDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookPreviewInstallRequest {
    pub auth: RemoteAuthProof,
    pub request: HookInstallPreviewRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderHookPreviewInstallResponse {
    pub preview: HookInstallPreview,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRefreshDetectedAgentVersionsRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRefreshDetectedAgentVersionsResponse {
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderListAgentCatalogRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderListAgentCatalogResponse {
    pub catalog: AgentCatalogListResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderListAcpCatalogPresetsRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderListAcpCatalogPresetsResponse {
    pub catalog: AcpProviderCatalogListResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderGetAcpProfileConfigRequest {
    pub auth: RemoteAuthProof,
    pub provider_profile_id: crate::ids::ProviderProfileId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderGetAcpProfileConfigResponse {
    pub config: AcpProviderConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderUpdateAcpProfileConfigRequest {
    pub auth: RemoteAuthProof,
    pub request: AcpProviderProfileUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderUpdateAcpProfileConfigResponse {
    pub profile: crate::provider::ProviderProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPreviewNativeImportRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderNativeImportPreviewRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPreviewNativeImportResponse {
    pub preview: ProviderNativeImportPreview,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCreateProfileFromImportRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderNativeImportCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCreateProfileFromImportResponse {
    pub result: ProviderNativeImportCreateResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPreviewNativeExportRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderNativeExportPreviewRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderPreviewNativeExportResponse {
    pub preview: ProviderNativeExportPreview,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderApplyNativeExportRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderNativeExportApplyRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderApplyNativeExportResponse {
    pub result: ProviderNativeExportApplyResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRollbackNativeExportRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderNativeExportRollbackRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRollbackNativeExportResponse {
    pub result: ProviderNativeExportRollbackResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderListNativeExportsRequest {
    pub auth: RemoteAuthProof,
    pub request: ProviderNativeExportListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderListNativeExportsResponse {
    pub exports: Vec<ProviderNativeExportRecordSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpListResponse {
    pub servers: Vec<McpServer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpAgentMatrixSetRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerSetAgentMatrixRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpAgentMatrixListRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerAgentMatrixListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpAgentMatrixListResponse {
    pub matrix: Vec<McpServerAgentMatrix>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpDiscoverRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerDiscoverRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpDiscoverResponse {
    pub discovery: McpServerDiscoveryResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpImportRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerImportRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpImportResponse {
    pub result: McpServerImportResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpValidateRequest {
    pub auth: RemoteAuthProof,
    pub request: McpServerValidateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpValidateResponse {
    pub result: McpServerValidationResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpMutationResponse {
    pub server: McpServer,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderMcpDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileSecretMutationRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentModelProviderProfileSecretValueUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileSecretMutationResponse {
    pub response: AgentModelProviderProfileSecretValueResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileSecretGetRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderProfileSecretValueRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileSecretGetResponse {
    pub response: AgentModelProviderProfileSecretValueResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentModelProviderProfileCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileCreateResponse {
    pub profile: ProviderProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: AgentModelProviderProfileUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileUpdateResponse {
    pub profile: ProviderProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderProfileDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDisplayOrderGetRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderDisplayOrderListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDisplayOrderSetRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderDisplayOrderSetRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileTestRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderProfileTestRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileFetchModelsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderProfileFetchModelsRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDraftFetchModelsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderDraftFetchModelsRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCapabilitySummaryListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderCapabilitySummaryListResponse {
    pub summaries: Vec<ProviderCapabilitySummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRunCapabilityProbesRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ProviderRunCapabilityProbesRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderRunCapabilityProbesResponse {
    pub result: crate::ProviderRunCapabilityProbesResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::provider::AgentModelProviderBindRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderBindResponse {
    pub profile: ProviderProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDisplayOrderGetResponse {
    pub order: crate::AgentModelProviderDisplayOrderListResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDisplayOrderSetResponse {
    pub order: crate::AgentModelProviderDisplayOrderSetResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileTestResponse {
    pub result: crate::AgentModelProviderProfileTestResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileFetchModelsResponse {
    pub response: crate::AgentModelProviderProfileFetchModelsResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDraftFetchModelsResponse {
    pub response: crate::AgentModelProviderDraftFetchModelsResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderDefaultResponse {
    pub selection: crate::AgentModelProviderDefaultSelection,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelSourceDefaultRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelSourceDefaultRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSetAgentModelSourceDefaultRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::SetAgentModelSourceDefaultRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClearAgentModelSourceDefaultRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ClearAgentModelSourceDefaultRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelSourceDefaultResponse {
    pub default_source: crate::AgentModelSourceDefault,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClearAgentModelSourceDefaultResponse {
    pub cleared: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderFetchModelsRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderFetchModelsRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderFetchModelsResponse {
    pub response: crate::ModelProviderFetchModelsResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderTestRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderTestRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderTestResponse {
    pub result: crate::ModelProviderTestResult,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderKeyTestRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderKeyTestRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderKeyTestResponse {
    pub result: crate::ModelProviderTestResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorStatusRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorStatusResponse {
    pub status: crate::OperatorStatusSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorConfigUpdateRequest {
    pub auth: RemoteAuthProof,
    pub config: crate::OperatorConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorPrincipalListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorPrincipalListResponse {
    pub principals: Vec<crate::OperatorPrincipal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorIssueTokenRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::OperatorIssueTokenRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorIssuedTokenResponse {
    pub issued: crate::OperatorIssuedToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorRotateTokenRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::OperatorRotateTokenRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorUpdatePrincipalRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::OperatorUpdatePrincipalRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorPrincipalResponse {
    pub principal: crate::OperatorPrincipal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorRevokePrincipalRequest {
    pub auth: RemoteAuthProof,
    pub principal_id: crate::OperatorPrincipalId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorRevokePrincipalResponse {
    pub revoked: bool,
    pub principal: crate::OperatorPrincipal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorDeletePrincipalRequest {
    pub auth: RemoteAuthProof,
    pub principal_id: crate::OperatorPrincipalId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorDeletePrincipalResponse {
    pub deleted: bool,
    pub principal: crate::OperatorPrincipal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorRevealTokenSecretRequest {
    pub auth: RemoteAuthProof,
    pub principal_id: crate::OperatorPrincipalId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorRevealTokenSecretResponse {
    pub token: crate::OperatorTokenSecret,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorAuditListRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::OperatorAuditListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOperatorAuditListResponse {
    pub records: Vec<crate::OperatorAuditRecord>,
}

// --- Provider / Model Routes / Catalog / Gateway / Helper AI / Relay / IM / Compute ---

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileDeleteRequest {
    pub auth: RemoteAuthProof,
    pub profile_id: crate::ModelProviderProfileId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProfileDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayInflightRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelGatewayInflightResponse {
    pub inflight: Vec<crate::GatewayInflight>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteListResponse {
    pub routes: Vec<crate::ModelRoute>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteBindingListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteBindingListResponse {
    pub bindings: Vec<crate::AgentModelRouteBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteCreateRequest {
    pub auth: RemoteAuthProof,
    pub route: crate::ModelRoute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelRouteUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteResponse {
    pub route: crate::ModelRoute,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteDeleteRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelRouteDeleteRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelRouteDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteBindRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelRouteBindRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteBindResponse {
    pub binding: crate::AgentModelRouteBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteUnbindRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelRouteUnbindRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteUnbindResponse {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteDefaultRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelRouteDefaultRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelRouteDefaultResponse {
    pub updated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelCatalogStatusRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelCatalogStatusResponse {
    pub status: crate::ModelCatalogStatus,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderProxyTestRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderProxyTestRequest,
}

impl fmt::Debug for RemoteModelProviderProxyTestRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteModelProviderProxyTestRequest")
            .field("auth", &self.auth)
            .field("request", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderEndpointProbeRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ModelProviderEndpointProbeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModelProviderEndpointProbeResponse {
    pub response: crate::ModelProviderEndpointProbeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileDetailRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::AgentModelProviderProfileDetailRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentModelProviderProfileDetailResponse {
    pub profile: ProviderProfile,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHelperCompleteRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::HelperCompletionRequest,
}

impl fmt::Debug for RemoteHelperCompleteRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteHelperCompleteRequest")
            .field("auth", &self.auth)
            .field("target", &self.request.target)
            .field("max_tokens", &self.request.max_tokens)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHelperCompleteResponse {
    pub completion: crate::HelperCompletion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSpeechStatus {
    pub available: bool,
    pub source: String,
    pub model_ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSpeechStatusRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSpeechStatusResponse {
    pub status: DesktopSpeechStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePrepareSpeechRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemotePrepareSpeechResponse {
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeAudioRequest {
    pub wav_base64: String,
    pub model: Option<String>,
    pub language: String,
    pub provider_profile_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeAudioResponse {
    pub text: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTranscribeAudioRequest {
    pub auth: RemoteAuthProof,
    pub request: TranscribeAudioRequest,
}

impl fmt::Debug for RemoteTranscribeAudioRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteTranscribeAudioRequest")
            .field("auth", &self.auth)
            .field("model", &self.request.model)
            .field("language", &self.request.language)
            .field("wav_base64_len", &self.request.wav_base64.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTranscribeAudioResponse {
    pub result: TranscribeAudioResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRelayStatusRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRelayStatusResponse {
    pub status: crate::RelayStatusSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelListRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelListResponse {
    pub channels: Vec<crate::ImChannelSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelCreateRequest {
    pub auth: RemoteAuthProof,
    pub draft: crate::ImChannelDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelResponse {
    pub channel: crate::ImChannelSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelEnabledRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImChannelEnabledRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelBotTokenRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImChannelSecretUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelAppSecretRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImChannelAppSecretUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelIdRequest {
    pub auth: RemoteAuthProof,
    pub channel_id: crate::ImChannelId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelDefaultSessionRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImChannelDefaultSessionUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelEventFilterRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImChannelEventFilterUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelLocaleRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImChannelLocaleUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelAckResponse {
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImChannelTestResponse {
    pub report: crate::ImChannelTestReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImPairingCodeCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: crate::ImPairingRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImPairingCodeResponse {
    pub pairing: crate::ImPairingCodeInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImPrincipalListResponse {
    pub principals: Vec<crate::ImPrincipalSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImPrincipalRevokeRequest {
    pub auth: RemoteAuthProof,
    pub principal_id: crate::ImPrincipalId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImBindingListResponse {
    pub bindings: Vec<crate::ImBindingSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImBindingRevokeRequest {
    pub auth: RemoteAuthProof,
    pub binding_id: crate::ImBindingId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeWorkersListRequest {
    pub auth: RemoteAuthProof,
    #[serde(default)]
    pub refresh_statuses: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeWorkersListResponse {
    pub workers: Vec<crate::ComputeWorkerSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeJobsListRequest {
    pub auth: RemoteAuthProof,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeJobsListResponse {
    pub jobs: Vec<crate::ComputeJobSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeWorkerSetEnabledRequest {
    pub auth: RemoteAuthProof,
    pub device_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeJobCancelRequest {
    pub auth: RemoteAuthProof,
    pub job_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeJobCancelResponse {
    pub job: crate::ComputeJobSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeWorkerPairingCodeRequest {
    pub auth: RemoteAuthProof,
    pub ttl_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteComputeWorkerPairingCodeResponse {
    pub result: crate::ComputeWorkerPairingCodeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStorageUsageRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStorageUsageResponse {
    pub usage: crate::StorageUsage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStorageClearRequest {
    pub auth: RemoteAuthProof,
    pub kind: crate::StorageCleanupKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStorageClearResponse {
    pub report: crate::StorageCleanupReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteNetworkProxyGetRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteNetworkProxySetRequest {
    pub auth: RemoteAuthProof,
    pub config: crate::RuntimeNetworkProxyConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteNetworkProxyResponse {
    pub config: crate::RuntimeNetworkProxyConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteNetworkProxyTestRequest {
    pub auth: RemoteAuthProof,
    pub config: crate::RuntimeNetworkProxyConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteNetworkProxyTestResponse {
    pub result: crate::RuntimeNetworkProxyTestResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateSnapshotRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateSnapshotResponse {
    pub snapshot: crate::AgentUpdateSummarySnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateSettingsGetRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateSettingsSetRequest {
    pub auth: RemoteAuthProof,
    pub settings: crate::AgentUpdateSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateSettingsResponse {
    pub settings: crate::AgentUpdateSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateCheckAllRequest {
    pub auth: RemoteAuthProof,
    pub reason: crate::AgentUpdateCheckReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateAllRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentUpdateOneRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentRollbackOneRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentSkipVersionRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentCancelPendingUpdateRequest {
    pub auth: RemoteAuthProof,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentDismissCompletedUpdatesRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteProviderRequest {
    ListAgentSummaries(RemoteAgentConfigSummaryListRequest),
    ListProfiles(RemoteProviderProfileListRequest),
    PreviewInjection(RemoteProviderInjectionPreviewRequest),
    ProjectionCapability(RemoteAgentProjectionCapabilityRequest),
    ProjectionPreview(RemoteAgentProjectionPreviewRequest),
    StartRuntimeProbe(RemoteAgentRuntimeProbeStartRequest),
    GetRuntimeProbe(RemoteAgentRuntimeProbeGetRequest),
    ListRuntimeProbes(RemoteAgentRuntimeProbeListRequest),
    CancelRuntimeProbe(RemoteAgentRuntimeProbeCancelRequest),
    ListHealthSummaries(RemoteProviderHealthSummaryListRequest),
    RunHealthProbes(RemoteProviderRunHealthProbesRequest),
    ListUsageSummaries(RemoteProviderUsageSummaryListRequest),
    ListFailoverRecommendations(RemoteProviderFailoverRecommendationListRequest),
    ListAgents(RemoteAgentListRequest),
    UpdateAgentConfig(RemoteAgentUpdateConfigRequest),
    RefreshAgentSnapshot(RemoteAgentRefreshAgentSnapshotRequest),
    ProbeAgentRuntimeOptions(RemoteAgentProbeRuntimeOptionsRequest),
    DiscoverOwnedModelCatalog(RemoteAgentOwnedModelCatalogRequest),
    InstallManagedAgent(RemoteAgentInstallManagedAgentRequest),
    RollbackManagedAgent(RemoteAgentRollbackManagedAgentRequest),
    CheckManagedAgentUpdate(RemoteAgentCheckManagedAgentUpdateRequest),
    UninstallManagedAgent(RemoteAgentUninstallManagedAgentRequest),
    DeleteAgentAuthCatalog(RemoteAgentDeleteAgentAuthCatalogRequest),
    CreateCustomAgent(RemoteCustomAgentCreateRequest),
    DeleteCustomAgent(RemoteCustomAgentDeleteRequest),
    ListModelProviderProfiles(RemoteModelProviderProfileListRequest),
    CreateModelProviderProfile(RemoteModelProviderProfileCreateRequest),
    UpdateModelProviderProfile(RemoteModelProviderProfileUpdateRequest),
    ListAgentRuntimeProfiles(RemoteAgentRuntimeProfileListRequest),
    CreateAgentRuntimeProfile(RemoteAgentRuntimeProfileCreateRequest),
    UpdateAgentRuntimeProfile(RemoteAgentRuntimeProfileUpdateRequest),
    ListAgentModelProviderBindings(RemoteAgentModelProviderBindingListRequest),
    CreateAgentModelProviderBinding(RemoteAgentModelProviderBindingCreateRequest),
    UpdateAgentModelProviderBinding(RemoteAgentModelProviderBindingUpdateRequest),
    MutateProviderCredentialSecret(RemoteProviderCredentialSecretMutationRequest),
    GetProviderCredentialSecret(RemoteProviderCredentialSecretGetRequest),
    SetAgentModelProviderDefault(RemoteAgentModelProviderDefaultRequest),
    GetAgentModelSourceDefault(RemoteAgentModelSourceDefaultRequest),
    SetAgentModelSourceDefault(RemoteSetAgentModelSourceDefaultRequest),
    ClearAgentModelSourceDefault(RemoteClearAgentModelSourceDefaultRequest),
    FetchModelProviderProfileModels(RemoteModelProviderFetchModelsRequest),
    TestModelProviderProfile(RemoteModelProviderTestRequest),
    TestModelProviderCredential(RemoteModelProviderKeyTestRequest),
    DeleteAgentModelProviderProfile(RemoteAgentModelProviderProfileDeleteRequest),
    BindAgentModelProvider(RemoteAgentModelProviderBindRequest),
    CreateAgentModelProviderProfile(RemoteAgentModelProviderProfileCreateRequest),
    UpdateAgentModelProviderProfile(RemoteAgentModelProviderProfileUpdateRequest),
    MutateAgentModelProviderProfileSecret(RemoteAgentModelProviderProfileSecretMutationRequest),
    GetAgentModelProviderProfileSecret(RemoteAgentModelProviderProfileSecretGetRequest),
    GetAgentModelProviderDisplayOrder(RemoteAgentModelProviderDisplayOrderGetRequest),
    SetAgentModelProviderDisplayOrder(RemoteAgentModelProviderDisplayOrderSetRequest),
    TestAgentModelProviderProfile(RemoteAgentModelProviderProfileTestRequest),
    FetchAgentModelProviderProfileModels(RemoteAgentModelProviderProfileFetchModelsRequest),
    FetchAgentModelProviderDraftModels(RemoteAgentModelProviderDraftFetchModelsRequest),
    ModelCapabilitySuggestion(RemoteModelCapabilitySuggestionRequest),
    CatalogOfferedModels(RemoteCatalogOfferedModelsRequest),
    ModelCanonicalIds(RemoteModelCanonicalIdsRequest),
    ModelGatewaySnapshot(RemoteModelGatewaySnapshotRequest),
    UpdateModelGatewaySettings(RemoteModelGatewaySettingsUpdateRequest),
    AddModelProviderCredential(RemoteAddModelProviderCredentialRequest),
    RemoveModelProviderCredential(RemoteRemoveModelProviderCredentialRequest),
    SetModelGatewayEnabled(RemoteModelGatewayEnabledRequest),
    SetModelGatewayAgent(RemoteModelGatewayAgentUpdateRequest),
    ListModelGatewayRequests(RemoteModelGatewayRequestListRequest),
    AnswerModelGatewayFailover(RemoteModelGatewayFailoverAnswerRequest),
    ClearModelGatewayRequests(RemoteModelGatewayClearRequest),
    ListCapabilitySummaries(RemoteProviderCapabilitySummaryListRequest),
    RunCapabilityProbes(RemoteProviderRunCapabilityProbesRequest),
    ListMcpServers(RemoteProviderMcpListRequest),
    CreateMcpServer(RemoteProviderMcpCreateRequest),
    UpdateMcpServer(RemoteProviderMcpUpdateRequest),
    DeleteMcpServer(RemoteProviderMcpDeleteRequest),
    SetMcpServerAgentMatrix(RemoteProviderMcpAgentMatrixSetRequest),
    ListMcpServerAgentMatrix(RemoteProviderMcpAgentMatrixListRequest),
    DiscoverMcpSources(RemoteProviderMcpDiscoverRequest),
    ImportMcpServers(RemoteProviderMcpImportRequest),
    ValidateMcpServer(RemoteProviderMcpValidateRequest),
    ManagementSnapshot(RemoteProviderManagementSnapshotRequest),
    RefreshDetectedAgentVersions(RemoteProviderRefreshDetectedAgentVersionsRequest),
    ListAgentCatalog(RemoteProviderListAgentCatalogRequest),
    ListAcpCatalogPresets(RemoteProviderListAcpCatalogPresetsRequest),
    GetAcpProfileConfig(RemoteProviderGetAcpProfileConfigRequest),
    UpdateAcpProfileConfig(RemoteProviderUpdateAcpProfileConfigRequest),
    PreviewNativeImport(RemoteProviderPreviewNativeImportRequest),
    CreateProfileFromImport(RemoteProviderCreateProfileFromImportRequest),
    PreviewNativeExport(RemoteProviderPreviewNativeExportRequest),
    ApplyNativeExport(RemoteProviderApplyNativeExportRequest),
    RollbackNativeExport(RemoteProviderRollbackNativeExportRequest),
    ListNativeExports(RemoteProviderListNativeExportsRequest),
    SkillList(RemoteProviderSkillListRequest),
    SkillCreate(RemoteProviderSkillCreateRequest),
    SkillUpdate(RemoteProviderSkillUpdateRequest),
    SkillDelete(RemoteProviderSkillDeleteRequest),
    SkillAgentMatrixSet(RemoteProviderSkillAgentMatrixSetRequest),
    SkillAgentMatrixList(RemoteProviderSkillAgentMatrixListRequest),
    SkillDiscover(RemoteProviderSkillDiscoverRequest),
    SkillImport(RemoteProviderSkillImportRequest),
    SkillValidate(RemoteProviderSkillValidateRequest),
    McpMarketSearch(RemoteProviderMcpMarketSearchRequest),
    McpMarketIcon(RemoteProviderMcpMarketIconRequest),
    MarketAsset(RemoteProviderMarketAssetRequest),
    McpMarketInstall(RemoteProviderMcpMarketInstallRequest),
    SkillMarketSearch(RemoteProviderSkillMarketSearchRequest),
    SkillMarketDocument(RemoteProviderSkillMarketDocumentRequest),
    SkillMarketSummary(RemoteProviderSkillMarketSummaryRequest),
    SkillMarketInstall(RemoteProviderSkillMarketInstallRequest),
    PromptList(RemoteProviderPromptListRequest),
    PromptCreate(RemoteProviderPromptCreateRequest),
    PromptUpdate(RemoteProviderPromptUpdateRequest),
    PromptDelete(RemoteProviderPromptDeleteRequest),
    PromptValidate(RemoteProviderPromptValidateRequest),
    PromptRecordUsage(RemoteProviderPromptRecordUsageRequest),
    HookList(RemoteProviderHookListRequest),
    HookCreate(RemoteProviderHookCreateRequest),
    HookUpdate(RemoteProviderHookUpdateRequest),
    HookDelete(RemoteProviderHookDeleteRequest),
    HookPreviewInstall(RemoteProviderHookPreviewInstallRequest),
    OperatorStatus(RemoteOperatorStatusRequest),
    UpdateOperatorConfig(RemoteOperatorConfigUpdateRequest),
    ListOperatorPrincipals(RemoteOperatorPrincipalListRequest),
    IssueOperatorToken(RemoteOperatorIssueTokenRequest),
    RotateOperatorToken(RemoteOperatorRotateTokenRequest),
    UpdateOperatorPrincipal(RemoteOperatorUpdatePrincipalRequest),
    RevokeOperatorPrincipal(RemoteOperatorRevokePrincipalRequest),
    DeleteOperatorPrincipal(RemoteOperatorDeletePrincipalRequest),
    RevealOperatorTokenSecret(RemoteOperatorRevealTokenSecretRequest),
    ListOperatorAudit(RemoteOperatorAuditListRequest),
    DeleteModelProviderProfile(RemoteModelProviderProfileDeleteRequest),
    ModelGatewayInflight(RemoteModelGatewayInflightRequest),
    ListModelRoutes(RemoteModelRouteListRequest),
    ListAllAgentModelRouteBindings(RemoteAgentModelRouteBindingListRequest),
    CreateModelRoute(RemoteModelRouteCreateRequest),
    UpdateModelRoute(RemoteModelRouteUpdateRequest),
    DeleteModelRoute(RemoteModelRouteDeleteRequest),
    BindAgentModelRoute(RemoteAgentModelRouteBindRequest),
    UnbindAgentModelRoute(RemoteAgentModelRouteUnbindRequest),
    SetAgentDefaultModelRoute(RemoteAgentModelRouteDefaultRequest),
    ModelCatalogStatus(RemoteModelCatalogStatusRequest),
    RefreshModelCatalog(RemoteModelCatalogStatusRequest),
    TestModelProviderProxy(RemoteModelProviderProxyTestRequest),
    ProbeModelProviderEndpoints(RemoteModelProviderEndpointProbeRequest),
    GetAgentModelProviderProfileDetail(RemoteAgentModelProviderProfileDetailRequest),
    HelperComplete(RemoteHelperCompleteRequest),
    SpeechStatus(RemoteSpeechStatusRequest),
    PrepareSpeech(RemotePrepareSpeechRequest),
    TranscribeAudio(RemoteTranscribeAudioRequest),
    RelayStatus(RemoteRelayStatusRequest),
    ListImChannels(RemoteImChannelListRequest),
    CreateImChannel(RemoteImChannelCreateRequest),
    SetImChannelEnabled(RemoteImChannelEnabledRequest),
    SetImChannelBotToken(RemoteImChannelBotTokenRequest),
    SetImChannelAppSecret(RemoteImChannelAppSecretRequest),
    DeleteImChannel(RemoteImChannelIdRequest),
    SetImChannelDefaultSession(RemoteImChannelDefaultSessionRequest),
    SetImChannelEventFilter(RemoteImChannelEventFilterRequest),
    SetImChannelLocale(RemoteImChannelLocaleRequest),
    TestImChannel(RemoteImChannelIdRequest),
    CreateImPairingCode(RemoteImPairingCodeCreateRequest),
    ListImPrincipals(RemoteImChannelIdRequest),
    RevokeImPrincipal(RemoteImPrincipalRevokeRequest),
    ListImBindings(RemoteImChannelIdRequest),
    RevokeImBinding(RemoteImBindingRevokeRequest),
    ListComputeWorkers(RemoteComputeWorkersListRequest),
    ListComputeJobs(RemoteComputeJobsListRequest),
    SetComputeWorkerEnabled(RemoteComputeWorkerSetEnabledRequest),
    CancelComputeJob(RemoteComputeJobCancelRequest),
    CreateComputeWorkerPairingCode(RemoteComputeWorkerPairingCodeRequest),
    GetStorageUsage(RemoteStorageUsageRequest),
    ClearStorage(RemoteStorageClearRequest),
    GetNetworkProxy(RemoteNetworkProxyGetRequest),
    SetNetworkProxy(RemoteNetworkProxySetRequest),
    TestNetworkProxy(RemoteNetworkProxyTestRequest),
    GetAgentUpdateSnapshot(RemoteAgentUpdateSnapshotRequest),
    GetAgentUpdateSettings(RemoteAgentUpdateSettingsGetRequest),
    SetAgentUpdateSettings(RemoteAgentUpdateSettingsSetRequest),
    CheckAllAgentUpdates(RemoteAgentUpdateCheckAllRequest),
    UpdateAllAgents(RemoteAgentUpdateAllRequest),
    UpdateAgent(RemoteAgentUpdateOneRequest),
    RollbackAgent(RemoteAgentRollbackOneRequest),
    SkipAgentVersion(RemoteAgentSkipVersionRequest),
    CancelPendingAgentUpdate(RemoteAgentCancelPendingUpdateRequest),
    DismissCompletedAgentUpdates(RemoteAgentDismissCompletedUpdatesRequest),
}

impl RemoteProviderRequest {
    /// Whether the request only reads, so cancelling it part-way leaves
    /// nothing behind. The Remote gateway cancels only these when an RPC
    /// times out or its connection closes; every other request runs to
    /// completion. The match is exhaustive so a new request has to be
    /// classified here. When unsure, a request is not read-only: finishing it
    /// costs a worker, cutting it short could apply half a change.
    pub const fn is_read_only(&self) -> bool {
        match self {
            Self::ListAgentSummaries(_)
            | Self::ListProfiles(_)
            | Self::PreviewInjection(_)
            | Self::ProjectionCapability(_)
            | Self::ProjectionPreview(_)
            | Self::GetRuntimeProbe(_)
            | Self::ListRuntimeProbes(_)
            | Self::ListHealthSummaries(_)
            | Self::ListUsageSummaries(_)
            | Self::ListFailoverRecommendations(_)
            | Self::ListAgents(_)
            | Self::ListModelProviderProfiles(_)
            | Self::ListAgentRuntimeProfiles(_)
            | Self::ListAgentModelProviderBindings(_)
            | Self::GetAgentModelSourceDefault(_)
            | Self::GetAgentModelProviderDisplayOrder(_)
            | Self::ModelCapabilitySuggestion(_)
            | Self::CatalogOfferedModels(_)
            | Self::ModelCanonicalIds(_)
            | Self::ModelGatewaySnapshot(_)
            | Self::ListModelGatewayRequests(_)
            | Self::ListCapabilitySummaries(_)
            | Self::ListMcpServers(_)
            | Self::ListMcpServerAgentMatrix(_)
            | Self::ManagementSnapshot(_)
            | Self::ListAgentCatalog(_)
            | Self::ListAcpCatalogPresets(_)
            | Self::GetAcpProfileConfig(_)
            | Self::PreviewNativeImport(_)
            | Self::PreviewNativeExport(_)
            | Self::ListNativeExports(_)
            | Self::SkillList(_)
            | Self::SkillAgentMatrixList(_)
            | Self::McpMarketSearch(_)
            | Self::SkillMarketSearch(_)
            | Self::SkillMarketDocument(_)
            | Self::SkillMarketSummary(_)
            | Self::PromptList(_)
            | Self::HookList(_)
            | Self::HookPreviewInstall(_)
            | Self::OperatorStatus(_)
            | Self::ListOperatorPrincipals(_)
            | Self::ListOperatorAudit(_)
            | Self::ModelGatewayInflight(_)
            | Self::ListModelRoutes(_)
            | Self::ListAllAgentModelRouteBindings(_)
            | Self::ModelCatalogStatus(_)
            | Self::GetAgentModelProviderProfileDetail(_)
            | Self::SpeechStatus(_)
            | Self::RelayStatus(_)
            | Self::ListImChannels(_)
            | Self::ListImPrincipals(_)
            | Self::ListImBindings(_)
            | Self::ListComputeWorkers(_)
            | Self::ListComputeJobs(_)
            | Self::GetStorageUsage(_)
            | Self::GetAgentUpdateSnapshot(_)
            | Self::GetAgentUpdateSettings(_) => true,
            Self::StartRuntimeProbe(_)
            | Self::CancelRuntimeProbe(_)
            | Self::RunHealthProbes(_)
            | Self::UpdateAgentConfig(_)
            | Self::RefreshAgentSnapshot(_)
            | Self::ProbeAgentRuntimeOptions(_)
            | Self::DiscoverOwnedModelCatalog(_)
            | Self::InstallManagedAgent(_)
            | Self::RollbackManagedAgent(_)
            | Self::CheckManagedAgentUpdate(_)
            | Self::UninstallManagedAgent(_)
            | Self::DeleteAgentAuthCatalog(_)
            | Self::CreateCustomAgent(_)
            | Self::DeleteCustomAgent(_)
            | Self::CreateModelProviderProfile(_)
            | Self::UpdateModelProviderProfile(_)
            | Self::CreateAgentRuntimeProfile(_)
            | Self::UpdateAgentRuntimeProfile(_)
            | Self::CreateAgentModelProviderBinding(_)
            | Self::UpdateAgentModelProviderBinding(_)
            | Self::MutateProviderCredentialSecret(_)
            | Self::GetProviderCredentialSecret(_)
            | Self::SetAgentModelProviderDefault(_)
            | Self::SetAgentModelSourceDefault(_)
            | Self::ClearAgentModelSourceDefault(_)
            | Self::FetchModelProviderProfileModels(_)
            | Self::TestModelProviderProfile(_)
            | Self::TestModelProviderCredential(_)
            | Self::DeleteAgentModelProviderProfile(_)
            | Self::BindAgentModelProvider(_)
            | Self::CreateAgentModelProviderProfile(_)
            | Self::UpdateAgentModelProviderProfile(_)
            | Self::MutateAgentModelProviderProfileSecret(_)
            | Self::GetAgentModelProviderProfileSecret(_)
            | Self::SetAgentModelProviderDisplayOrder(_)
            | Self::TestAgentModelProviderProfile(_)
            | Self::FetchAgentModelProviderProfileModels(_)
            | Self::FetchAgentModelProviderDraftModels(_)
            | Self::UpdateModelGatewaySettings(_)
            | Self::AddModelProviderCredential(_)
            | Self::RemoveModelProviderCredential(_)
            | Self::SetModelGatewayEnabled(_)
            | Self::SetModelGatewayAgent(_)
            | Self::AnswerModelGatewayFailover(_)
            | Self::ClearModelGatewayRequests(_)
            | Self::RunCapabilityProbes(_)
            | Self::CreateMcpServer(_)
            | Self::UpdateMcpServer(_)
            | Self::DeleteMcpServer(_)
            | Self::SetMcpServerAgentMatrix(_)
            | Self::DiscoverMcpSources(_)
            | Self::ImportMcpServers(_)
            | Self::ValidateMcpServer(_)
            | Self::RefreshDetectedAgentVersions(_)
            | Self::UpdateAcpProfileConfig(_)
            | Self::CreateProfileFromImport(_)
            | Self::ApplyNativeExport(_)
            | Self::RollbackNativeExport(_)
            | Self::SkillCreate(_)
            | Self::SkillUpdate(_)
            | Self::SkillDelete(_)
            | Self::SkillAgentMatrixSet(_)
            | Self::SkillDiscover(_)
            | Self::SkillImport(_)
            | Self::SkillValidate(_)
            | Self::McpMarketIcon(_)
            | Self::MarketAsset(_)
            | Self::McpMarketInstall(_)
            | Self::SkillMarketInstall(_)
            | Self::PromptCreate(_)
            | Self::PromptUpdate(_)
            | Self::PromptDelete(_)
            | Self::PromptValidate(_)
            | Self::PromptRecordUsage(_)
            | Self::HookCreate(_)
            | Self::HookUpdate(_)
            | Self::HookDelete(_)
            | Self::UpdateOperatorConfig(_)
            | Self::IssueOperatorToken(_)
            | Self::RotateOperatorToken(_)
            | Self::UpdateOperatorPrincipal(_)
            | Self::RevokeOperatorPrincipal(_)
            | Self::DeleteOperatorPrincipal(_)
            | Self::RevealOperatorTokenSecret(_)
            | Self::DeleteModelProviderProfile(_)
            | Self::CreateModelRoute(_)
            | Self::UpdateModelRoute(_)
            | Self::DeleteModelRoute(_)
            | Self::BindAgentModelRoute(_)
            | Self::UnbindAgentModelRoute(_)
            | Self::SetAgentDefaultModelRoute(_)
            | Self::RefreshModelCatalog(_)
            | Self::TestModelProviderProxy(_)
            | Self::ProbeModelProviderEndpoints(_)
            | Self::HelperComplete(_)
            | Self::PrepareSpeech(_)
            | Self::TranscribeAudio(_)
            | Self::CreateImChannel(_)
            | Self::SetImChannelEnabled(_)
            | Self::SetImChannelBotToken(_)
            | Self::SetImChannelAppSecret(_)
            | Self::DeleteImChannel(_)
            | Self::SetImChannelDefaultSession(_)
            | Self::SetImChannelEventFilter(_)
            | Self::SetImChannelLocale(_)
            | Self::TestImChannel(_)
            | Self::CreateImPairingCode(_)
            | Self::RevokeImPrincipal(_)
            | Self::RevokeImBinding(_)
            | Self::SetComputeWorkerEnabled(_)
            | Self::CancelComputeJob(_)
            | Self::CreateComputeWorkerPairingCode(_)
            | Self::ClearStorage(_)
            | Self::GetNetworkProxy(_)
            | Self::SetNetworkProxy(_)
            | Self::TestNetworkProxy(_)
            | Self::CheckAllAgentUpdates(_)
            | Self::SetAgentUpdateSettings(_)
            | Self::UpdateAllAgents(_)
            | Self::UpdateAgent(_)
            | Self::RollbackAgent(_)
            | Self::SkipAgentVersion(_)
            | Self::CancelPendingAgentUpdate(_)
            | Self::DismissCompletedAgentUpdates(_) => false,
        }
    }

    /// Whether the request changes Provider state. Mutations require
    /// `MutateProviderSettings`, an idempotency key, and an audit record.
    pub const fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::StartRuntimeProbe(_)
                | Self::CancelRuntimeProbe(_)
                | Self::RunHealthProbes(_)
                | Self::CreateCustomAgent(_)
                | Self::DeleteCustomAgent(_)
                | Self::CreateModelProviderProfile(_)
                | Self::UpdateModelProviderProfile(_)
                | Self::CreateAgentRuntimeProfile(_)
                | Self::UpdateAgentRuntimeProfile(_)
                | Self::CreateAgentModelProviderBinding(_)
                | Self::UpdateAgentModelProviderBinding(_)
                | Self::MutateProviderCredentialSecret(_)
                | Self::SetAgentModelProviderDefault(_)
                | Self::SetAgentModelSourceDefault(_)
                | Self::ClearAgentModelSourceDefault(_)
                | Self::RefreshDetectedAgentVersions(_)
                | Self::UpdateAcpProfileConfig(_)
                | Self::CreateProfileFromImport(_)
                | Self::ApplyNativeExport(_)
                | Self::RollbackNativeExport(_)
                | Self::CreateAgentModelProviderProfile(_)
                | Self::UpdateAgentModelProviderProfile(_)
                | Self::MutateAgentModelProviderProfileSecret(_)
                | Self::UpdateAgentConfig(_)
                | Self::RefreshAgentSnapshot(_)
                | Self::ProbeAgentRuntimeOptions(_)
                | Self::InstallManagedAgent(_)
                | Self::RollbackManagedAgent(_)
                | Self::CheckManagedAgentUpdate(_)
                | Self::UninstallManagedAgent(_)
                | Self::DeleteAgentAuthCatalog(_)
                | Self::McpMarketInstall(_)
                | Self::SkillMarketInstall(_)
                | Self::UpdateOperatorConfig(_)
                | Self::IssueOperatorToken(_)
                | Self::RotateOperatorToken(_)
                | Self::UpdateOperatorPrincipal(_)
                | Self::RevokeOperatorPrincipal(_)
                | Self::DeleteOperatorPrincipal(_)
                | Self::DeleteModelProviderProfile(_)
                | Self::CreateModelRoute(_)
                | Self::UpdateModelRoute(_)
                | Self::DeleteModelRoute(_)
                | Self::BindAgentModelRoute(_)
                | Self::UnbindAgentModelRoute(_)
                | Self::SetAgentDefaultModelRoute(_)
                | Self::CreateImChannel(_)
                | Self::SetImChannelEnabled(_)
                | Self::SetImChannelBotToken(_)
                | Self::SetImChannelAppSecret(_)
                | Self::DeleteImChannel(_)
                | Self::SetImChannelDefaultSession(_)
                | Self::SetImChannelEventFilter(_)
                | Self::SetImChannelLocale(_)
                | Self::CreateImPairingCode(_)
                | Self::RevokeImPrincipal(_)
                | Self::RevokeImBinding(_)
                | Self::SetComputeWorkerEnabled(_)
                | Self::CancelComputeJob(_)
                | Self::CreateComputeWorkerPairingCode(_)
                | Self::ClearStorage(_)
                | Self::SetNetworkProxy(_)
                | Self::SetAgentUpdateSettings(_)
                | Self::UpdateAllAgents(_)
                | Self::UpdateAgent(_)
                | Self::RollbackAgent(_)
                | Self::SkipAgentVersion(_)
                | Self::CancelPendingAgentUpdate(_)
                | Self::DismissCompletedAgentUpdates(_)
        )
    }

    pub const fn operation_kind(&self) -> RemoteProviderOperationKind {
        match self {
            Self::ListAgentSummaries(_) => RemoteProviderOperationKind::ListAgentSummaries,
            Self::ListProfiles(_) => RemoteProviderOperationKind::ListProfiles,
            Self::PreviewInjection(_) => RemoteProviderOperationKind::PreviewInjection,
            Self::ProjectionCapability(_) => RemoteProviderOperationKind::ProjectionCapability,
            Self::ProjectionPreview(_) => RemoteProviderOperationKind::ProjectionPreview,
            Self::StartRuntimeProbe(_) => RemoteProviderOperationKind::StartRuntimeProbe,
            Self::GetRuntimeProbe(_) => RemoteProviderOperationKind::GetRuntimeProbe,
            Self::ListRuntimeProbes(_) => RemoteProviderOperationKind::ListRuntimeProbes,
            Self::CancelRuntimeProbe(_) => RemoteProviderOperationKind::CancelRuntimeProbe,
            Self::ListHealthSummaries(_) => RemoteProviderOperationKind::ListHealthSummaries,
            Self::RunHealthProbes(_) => RemoteProviderOperationKind::RunHealthProbes,
            Self::ListUsageSummaries(_) => RemoteProviderOperationKind::ListUsageSummaries,
            Self::ListFailoverRecommendations(_) => {
                RemoteProviderOperationKind::ListFailoverRecommendations
            }
            Self::ListAgents(_) => RemoteProviderOperationKind::ListAgents,
            Self::UpdateAgentConfig(_) => RemoteProviderOperationKind::UpdateAgentConfig,
            Self::RefreshAgentSnapshot(_) => RemoteProviderOperationKind::RefreshAgentSnapshot,
            Self::ProbeAgentRuntimeOptions(_) => {
                RemoteProviderOperationKind::ProbeAgentRuntimeOptions
            }
            Self::DiscoverOwnedModelCatalog(_) => {
                RemoteProviderOperationKind::DiscoverOwnedModelCatalog
            }
            Self::InstallManagedAgent(_) => RemoteProviderOperationKind::InstallManagedAgent,
            Self::RollbackManagedAgent(_) => RemoteProviderOperationKind::RollbackManagedAgent,
            Self::CheckManagedAgentUpdate(_) => {
                RemoteProviderOperationKind::CheckManagedAgentUpdate
            }
            Self::UninstallManagedAgent(_) => RemoteProviderOperationKind::UninstallManagedAgent,
            Self::DeleteAgentAuthCatalog(_) => RemoteProviderOperationKind::DeleteAgentAuthCatalog,
            Self::CreateCustomAgent(_) => RemoteProviderOperationKind::CreateCustomAgent,
            Self::DeleteCustomAgent(_) => RemoteProviderOperationKind::DeleteCustomAgent,
            Self::ListModelProviderProfiles(_) => {
                RemoteProviderOperationKind::ListModelProviderProfiles
            }
            Self::CreateModelProviderProfile(_) => {
                RemoteProviderOperationKind::CreateModelProviderProfile
            }
            Self::UpdateModelProviderProfile(_) => {
                RemoteProviderOperationKind::UpdateModelProviderProfile
            }
            Self::ListAgentRuntimeProfiles(_) => {
                RemoteProviderOperationKind::ListAgentRuntimeProfiles
            }
            Self::CreateAgentRuntimeProfile(_) => {
                RemoteProviderOperationKind::CreateAgentRuntimeProfile
            }
            Self::UpdateAgentRuntimeProfile(_) => {
                RemoteProviderOperationKind::UpdateAgentRuntimeProfile
            }
            Self::ListAgentModelProviderBindings(_) => {
                RemoteProviderOperationKind::ListAgentModelProviderBindings
            }
            Self::CreateAgentModelProviderBinding(_) => {
                RemoteProviderOperationKind::CreateAgentModelProviderBinding
            }
            Self::UpdateAgentModelProviderBinding(_) => {
                RemoteProviderOperationKind::UpdateAgentModelProviderBinding
            }
            Self::MutateProviderCredentialSecret(_) => {
                RemoteProviderOperationKind::MutateProviderCredentialSecret
            }
            Self::GetProviderCredentialSecret(_) => {
                RemoteProviderOperationKind::GetProviderCredentialSecret
            }
            Self::SetAgentModelProviderDefault(_) => {
                RemoteProviderOperationKind::SetAgentModelProviderDefault
            }
            Self::GetAgentModelSourceDefault(_) => {
                RemoteProviderOperationKind::GetAgentModelSourceDefault
            }
            Self::SetAgentModelSourceDefault(_) => {
                RemoteProviderOperationKind::SetAgentModelSourceDefault
            }
            Self::ClearAgentModelSourceDefault(_) => {
                RemoteProviderOperationKind::ClearAgentModelSourceDefault
            }
            Self::FetchModelProviderProfileModels(_) => {
                RemoteProviderOperationKind::FetchModelProviderProfileModels
            }
            Self::TestModelProviderProfile(_) => {
                RemoteProviderOperationKind::TestModelProviderProfile
            }
            Self::TestModelProviderCredential(_) => {
                RemoteProviderOperationKind::TestModelProviderCredential
            }
            Self::DeleteAgentModelProviderProfile(_) => {
                RemoteProviderOperationKind::DeleteAgentModelProviderProfile
            }
            Self::BindAgentModelProvider(_) => RemoteProviderOperationKind::BindAgentModelProvider,
            Self::CreateAgentModelProviderProfile(_) => {
                RemoteProviderOperationKind::CreateAgentModelProviderProfile
            }
            Self::UpdateAgentModelProviderProfile(_) => {
                RemoteProviderOperationKind::UpdateAgentModelProviderProfile
            }
            Self::MutateAgentModelProviderProfileSecret(_) => {
                RemoteProviderOperationKind::MutateAgentModelProviderProfileSecret
            }
            Self::GetAgentModelProviderProfileSecret(_) => {
                RemoteProviderOperationKind::GetAgentModelProviderProfileSecret
            }
            Self::GetAgentModelProviderDisplayOrder(_) => {
                RemoteProviderOperationKind::GetAgentModelProviderDisplayOrder
            }
            Self::SetAgentModelProviderDisplayOrder(_) => {
                RemoteProviderOperationKind::SetAgentModelProviderDisplayOrder
            }
            Self::TestAgentModelProviderProfile(_) => {
                RemoteProviderOperationKind::TestAgentModelProviderProfile
            }
            Self::FetchAgentModelProviderProfileModels(_) => {
                RemoteProviderOperationKind::FetchAgentModelProviderProfileModels
            }
            Self::FetchAgentModelProviderDraftModels(_) => {
                RemoteProviderOperationKind::FetchAgentModelProviderDraftModels
            }
            Self::ModelCapabilitySuggestion(_) => {
                RemoteProviderOperationKind::ModelCapabilitySuggestion
            }
            Self::CatalogOfferedModels(_) => RemoteProviderOperationKind::CatalogOfferedModels,
            Self::ModelCanonicalIds(_) => RemoteProviderOperationKind::ModelCanonicalIds,
            Self::ModelGatewaySnapshot(_) => RemoteProviderOperationKind::ModelGatewaySnapshot,
            Self::UpdateModelGatewaySettings(_) => {
                RemoteProviderOperationKind::UpdateModelGatewaySettings
            }
            Self::AddModelProviderCredential(_) => {
                RemoteProviderOperationKind::AddModelProviderCredential
            }
            Self::RemoveModelProviderCredential(_) => {
                RemoteProviderOperationKind::RemoveModelProviderCredential
            }
            Self::SetModelGatewayEnabled(_) => RemoteProviderOperationKind::SetModelGatewayEnabled,
            Self::SetModelGatewayAgent(_) => RemoteProviderOperationKind::SetModelGatewayAgent,
            Self::ListModelGatewayRequests(_) => {
                RemoteProviderOperationKind::ListModelGatewayRequests
            }
            Self::AnswerModelGatewayFailover(_) => {
                RemoteProviderOperationKind::AnswerModelGatewayFailover
            }
            Self::ClearModelGatewayRequests(_) => {
                RemoteProviderOperationKind::ClearModelGatewayRequests
            }
            Self::ListCapabilitySummaries(_) => {
                RemoteProviderOperationKind::ListCapabilitySummaries
            }
            Self::RunCapabilityProbes(_) => RemoteProviderOperationKind::RunCapabilityProbes,
            Self::ListMcpServers(_) => RemoteProviderOperationKind::ListMcpServers,
            Self::CreateMcpServer(_) => RemoteProviderOperationKind::CreateMcpServer,
            Self::UpdateMcpServer(_) => RemoteProviderOperationKind::UpdateMcpServer,
            Self::DeleteMcpServer(_) => RemoteProviderOperationKind::DeleteMcpServer,
            Self::SetMcpServerAgentMatrix(_) => {
                RemoteProviderOperationKind::SetMcpServerAgentMatrix
            }
            Self::ListMcpServerAgentMatrix(_) => {
                RemoteProviderOperationKind::ListMcpServerAgentMatrix
            }
            Self::DiscoverMcpSources(_) => RemoteProviderOperationKind::DiscoverMcpSources,
            Self::ImportMcpServers(_) => RemoteProviderOperationKind::ImportMcpServers,
            Self::ValidateMcpServer(_) => RemoteProviderOperationKind::ValidateMcpServer,
            Self::ManagementSnapshot(_) => RemoteProviderOperationKind::ManagementSnapshot,
            Self::RefreshDetectedAgentVersions(_) => {
                RemoteProviderOperationKind::RefreshDetectedAgentVersions
            }
            Self::ListAgentCatalog(_) => RemoteProviderOperationKind::ListAgentCatalog,
            Self::ListAcpCatalogPresets(_) => RemoteProviderOperationKind::ListAcpCatalogPresets,
            Self::GetAcpProfileConfig(_) => RemoteProviderOperationKind::GetAcpProfileConfig,
            Self::UpdateAcpProfileConfig(_) => RemoteProviderOperationKind::UpdateAcpProfileConfig,
            Self::PreviewNativeImport(_) => RemoteProviderOperationKind::PreviewNativeImport,
            Self::CreateProfileFromImport(_) => {
                RemoteProviderOperationKind::CreateProfileFromImport
            }
            Self::PreviewNativeExport(_) => RemoteProviderOperationKind::PreviewNativeExport,
            Self::ApplyNativeExport(_) => RemoteProviderOperationKind::ApplyNativeExport,
            Self::RollbackNativeExport(_) => RemoteProviderOperationKind::RollbackNativeExport,
            Self::ListNativeExports(_) => RemoteProviderOperationKind::ListNativeExports,
            Self::SkillList(_) => RemoteProviderOperationKind::SkillList,
            Self::SkillCreate(_) => RemoteProviderOperationKind::SkillCreate,
            Self::SkillUpdate(_) => RemoteProviderOperationKind::SkillUpdate,
            Self::SkillDelete(_) => RemoteProviderOperationKind::SkillDelete,
            Self::SkillAgentMatrixSet(_) => RemoteProviderOperationKind::SkillAgentMatrixSet,
            Self::SkillAgentMatrixList(_) => RemoteProviderOperationKind::SkillAgentMatrixList,
            Self::SkillDiscover(_) => RemoteProviderOperationKind::SkillDiscover,
            Self::SkillImport(_) => RemoteProviderOperationKind::SkillImport,
            Self::SkillValidate(_) => RemoteProviderOperationKind::SkillValidate,
            Self::McpMarketSearch(_) => RemoteProviderOperationKind::McpMarketSearch,
            Self::McpMarketIcon(_) => RemoteProviderOperationKind::McpMarketIcon,
            Self::MarketAsset(_) => RemoteProviderOperationKind::MarketAsset,
            Self::McpMarketInstall(_) => RemoteProviderOperationKind::McpMarketInstall,
            Self::SkillMarketSearch(_) => RemoteProviderOperationKind::SkillMarketSearch,
            Self::SkillMarketSummary(_) => RemoteProviderOperationKind::SkillMarketSummary,
            Self::SkillMarketDocument(_) => RemoteProviderOperationKind::SkillMarketDocument,
            Self::SkillMarketInstall(_) => RemoteProviderOperationKind::SkillMarketInstall,
            Self::PromptList(_) => RemoteProviderOperationKind::PromptList,
            Self::PromptCreate(_) => RemoteProviderOperationKind::PromptCreate,
            Self::PromptUpdate(_) => RemoteProviderOperationKind::PromptUpdate,
            Self::PromptDelete(_) => RemoteProviderOperationKind::PromptDelete,
            Self::PromptValidate(_) => RemoteProviderOperationKind::PromptValidate,
            Self::PromptRecordUsage(_) => RemoteProviderOperationKind::PromptRecordUsage,
            Self::HookList(_) => RemoteProviderOperationKind::HookList,
            Self::HookCreate(_) => RemoteProviderOperationKind::HookCreate,
            Self::HookUpdate(_) => RemoteProviderOperationKind::HookUpdate,
            Self::HookDelete(_) => RemoteProviderOperationKind::HookDelete,
            Self::HookPreviewInstall(_) => RemoteProviderOperationKind::HookPreviewInstall,
            Self::OperatorStatus(_) => RemoteProviderOperationKind::OperatorStatus,
            Self::UpdateOperatorConfig(_) => RemoteProviderOperationKind::UpdateOperatorConfig,
            Self::ListOperatorPrincipals(_) => RemoteProviderOperationKind::ListOperatorPrincipals,
            Self::IssueOperatorToken(_) => RemoteProviderOperationKind::IssueOperatorToken,
            Self::RotateOperatorToken(_) => RemoteProviderOperationKind::RotateOperatorToken,
            Self::UpdateOperatorPrincipal(_) => {
                RemoteProviderOperationKind::UpdateOperatorPrincipal
            }
            Self::RevokeOperatorPrincipal(_) => {
                RemoteProviderOperationKind::RevokeOperatorPrincipal
            }
            Self::DeleteOperatorPrincipal(_) => {
                RemoteProviderOperationKind::DeleteOperatorPrincipal
            }
            Self::RevealOperatorTokenSecret(_) => {
                RemoteProviderOperationKind::RevealOperatorTokenSecret
            }
            Self::ListOperatorAudit(_) => RemoteProviderOperationKind::ListOperatorAudit,
            Self::DeleteModelProviderProfile(_) => {
                RemoteProviderOperationKind::DeleteModelProviderProfile
            }
            Self::ModelGatewayInflight(_) => RemoteProviderOperationKind::ModelGatewayInflight,
            Self::ListModelRoutes(_) => RemoteProviderOperationKind::ListModelRoutes,
            Self::ListAllAgentModelRouteBindings(_) => {
                RemoteProviderOperationKind::ListAllAgentModelRouteBindings
            }
            Self::CreateModelRoute(_) => RemoteProviderOperationKind::CreateModelRoute,
            Self::UpdateModelRoute(_) => RemoteProviderOperationKind::UpdateModelRoute,
            Self::DeleteModelRoute(_) => RemoteProviderOperationKind::DeleteModelRoute,
            Self::BindAgentModelRoute(_) => RemoteProviderOperationKind::BindAgentModelRoute,
            Self::UnbindAgentModelRoute(_) => RemoteProviderOperationKind::UnbindAgentModelRoute,
            Self::SetAgentDefaultModelRoute(_) => {
                RemoteProviderOperationKind::SetAgentDefaultModelRoute
            }
            Self::ModelCatalogStatus(_) => RemoteProviderOperationKind::ModelCatalogStatus,
            Self::RefreshModelCatalog(_) => RemoteProviderOperationKind::RefreshModelCatalog,
            Self::TestModelProviderProxy(_) => RemoteProviderOperationKind::TestModelProviderProxy,
            Self::ProbeModelProviderEndpoints(_) => {
                RemoteProviderOperationKind::ProbeModelProviderEndpoints
            }
            Self::GetAgentModelProviderProfileDetail(_) => {
                RemoteProviderOperationKind::GetAgentModelProviderProfileDetail
            }
            Self::HelperComplete(_) => RemoteProviderOperationKind::HelperComplete,
            Self::SpeechStatus(_) => RemoteProviderOperationKind::SpeechStatus,
            Self::PrepareSpeech(_) => RemoteProviderOperationKind::PrepareSpeech,
            Self::TranscribeAudio(_) => RemoteProviderOperationKind::TranscribeAudio,
            Self::RelayStatus(_) => RemoteProviderOperationKind::RelayStatus,
            Self::ListImChannels(_) => RemoteProviderOperationKind::ListImChannels,
            Self::CreateImChannel(_) => RemoteProviderOperationKind::CreateImChannel,
            Self::SetImChannelEnabled(_) => RemoteProviderOperationKind::SetImChannelEnabled,
            Self::SetImChannelBotToken(_) => RemoteProviderOperationKind::SetImChannelBotToken,
            Self::SetImChannelAppSecret(_) => RemoteProviderOperationKind::SetImChannelAppSecret,
            Self::DeleteImChannel(_) => RemoteProviderOperationKind::DeleteImChannel,
            Self::SetImChannelDefaultSession(_) => {
                RemoteProviderOperationKind::SetImChannelDefaultSession
            }
            Self::SetImChannelEventFilter(_) => {
                RemoteProviderOperationKind::SetImChannelEventFilter
            }
            Self::SetImChannelLocale(_) => RemoteProviderOperationKind::SetImChannelLocale,
            Self::TestImChannel(_) => RemoteProviderOperationKind::TestImChannel,
            Self::CreateImPairingCode(_) => RemoteProviderOperationKind::CreateImPairingCode,
            Self::ListImPrincipals(_) => RemoteProviderOperationKind::ListImPrincipals,
            Self::RevokeImPrincipal(_) => RemoteProviderOperationKind::RevokeImPrincipal,
            Self::ListImBindings(_) => RemoteProviderOperationKind::ListImBindings,
            Self::RevokeImBinding(_) => RemoteProviderOperationKind::RevokeImBinding,
            Self::ListComputeWorkers(_) => RemoteProviderOperationKind::ListComputeWorkers,
            Self::ListComputeJobs(_) => RemoteProviderOperationKind::ListComputeJobs,
            Self::SetComputeWorkerEnabled(_) => {
                RemoteProviderOperationKind::SetComputeWorkerEnabled
            }
            Self::CancelComputeJob(_) => RemoteProviderOperationKind::CancelComputeJob,
            Self::CreateComputeWorkerPairingCode(_) => {
                RemoteProviderOperationKind::CreateComputeWorkerPairingCode
            }
            Self::GetStorageUsage(_) => RemoteProviderOperationKind::GetStorageUsage,
            Self::ClearStorage(_) => RemoteProviderOperationKind::ClearStorage,
            Self::GetNetworkProxy(_) => RemoteProviderOperationKind::GetNetworkProxy,
            Self::SetNetworkProxy(_) => RemoteProviderOperationKind::SetNetworkProxy,
            Self::TestNetworkProxy(_) => RemoteProviderOperationKind::TestNetworkProxy,
            Self::GetAgentUpdateSnapshot(_) => RemoteProviderOperationKind::GetAgentUpdateSnapshot,
            Self::GetAgentUpdateSettings(_) => RemoteProviderOperationKind::GetAgentUpdateSettings,
            Self::SetAgentUpdateSettings(_) => RemoteProviderOperationKind::SetAgentUpdateSettings,
            Self::CheckAllAgentUpdates(_) => RemoteProviderOperationKind::CheckAllAgentUpdates,
            Self::UpdateAllAgents(_) => RemoteProviderOperationKind::UpdateAllAgents,
            Self::UpdateAgent(_) => RemoteProviderOperationKind::UpdateAgent,
            Self::RollbackAgent(_) => RemoteProviderOperationKind::RollbackAgent,
            Self::SkipAgentVersion(_) => RemoteProviderOperationKind::SkipAgentVersion,
            Self::CancelPendingAgentUpdate(_) => {
                RemoteProviderOperationKind::CancelPendingAgentUpdate
            }
            Self::DismissCompletedAgentUpdates(_) => {
                RemoteProviderOperationKind::DismissCompletedAgentUpdates
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHandshakeRequest {
    pub client_name: String,
    pub client_version: Option<String>,
    pub device_id: Option<DeviceId>,
    pub last_seen: Vec<RemoteCatchUpCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHandshakeResponse {
    pub protocol_version: RemoteProtocolVersion,
    pub server_name: String,
    pub server_version: String,
    pub capabilities: RemoteCapabilitySummary,
    pub server_time_ms: i64,
}

impl RemoteHandshakeResponse {
    pub fn foundation(server_name: impl Into<String>, server_version: impl Into<String>) -> Self {
        Self {
            protocol_version: RemoteProtocolVersion::foundation(),
            server_name: server_name.into(),
            server_version: server_version.into(),
            capabilities: RemoteCapabilitySummary::foundation(),
            server_time_ms: unix_timestamp_ms(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteEnvelopeStatus {
    Ok,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteOperationKind {
    Handshake,
    Health,
    Info,
    CatchUp,
    AgentSession,
    WorkspaceFile,
    Git,
    Terminal,
    ProviderSettings,
    DeviceManagement,
    ScheduledTasks,
    Automation,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAutomationOperationKind {
    ListGraphs,
    CreateGraph,
    UpdateGraph,
    ReplaceDefinition,
    SetStatus,
    ArchiveGraph,
    ListRuns,
    ListSteps,
    StartRun,
    ResumeRun,
    CancelRun,
}

/// Automation graph and run management requests.
///
/// The authority owns the graph store and the run engine, so the Management
/// Center's Automation section drives both through these requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteAutomationRequest {
    ListGraphs(RemoteAutomationGraphListRequest),
    CreateGraph(RemoteAutomationGraphCreateRequest),
    UpdateGraph(RemoteAutomationGraphUpdateRequest),
    ReplaceDefinition(RemoteAutomationDefinitionUpdateRequest),
    SetStatus(RemoteAutomationSetStatusRequest),
    ArchiveGraph(RemoteAutomationArchiveRequest),
    ListRuns(RemoteAutomationRunListRequest),
    ListSteps(RemoteAutomationStepListRequest),
    StartRun(RemoteAutomationRunStartRequest),
    ResumeRun(RemoteAutomationRunResumeRequest),
    CancelRun(RemoteAutomationRunCancelRequest),
}

impl RemoteAutomationRequest {
    /// Whether the request only reads, so cancelling it part-way leaves
    /// nothing behind. The Remote gateway cancels only these when an RPC
    /// times out or its connection closes; every other request runs to
    /// completion. The match is exhaustive so a new request has to be
    /// classified here. When unsure, a request is not read-only: finishing it
    /// costs a worker, cutting it short could apply half a change.
    pub const fn is_read_only(&self) -> bool {
        match self {
            Self::ListGraphs(_) | Self::ListRuns(_) | Self::ListSteps(_) => true,
            Self::CreateGraph(_)
            | Self::UpdateGraph(_)
            | Self::ReplaceDefinition(_)
            | Self::SetStatus(_)
            | Self::ArchiveGraph(_)
            | Self::StartRun(_)
            | Self::ResumeRun(_)
            | Self::CancelRun(_) => false,
        }
    }

    pub const fn operation_kind(&self) -> RemoteAutomationOperationKind {
        match self {
            Self::ListGraphs(_) => RemoteAutomationOperationKind::ListGraphs,
            Self::CreateGraph(_) => RemoteAutomationOperationKind::CreateGraph,
            Self::UpdateGraph(_) => RemoteAutomationOperationKind::UpdateGraph,
            Self::ReplaceDefinition(_) => RemoteAutomationOperationKind::ReplaceDefinition,
            Self::SetStatus(_) => RemoteAutomationOperationKind::SetStatus,
            Self::ArchiveGraph(_) => RemoteAutomationOperationKind::ArchiveGraph,
            Self::ListRuns(_) => RemoteAutomationOperationKind::ListRuns,
            Self::ListSteps(_) => RemoteAutomationOperationKind::ListSteps,
            Self::StartRun(_) => RemoteAutomationOperationKind::StartRun,
            Self::ResumeRun(_) => RemoteAutomationOperationKind::ResumeRun,
            Self::CancelRun(_) => RemoteAutomationOperationKind::CancelRun,
        }
    }

    /// Whether the request mutates the authoritative automation store or
    /// advances a run.
    pub const fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::CreateGraph(_)
                | Self::UpdateGraph(_)
                | Self::ReplaceDefinition(_)
                | Self::SetStatus(_)
                | Self::ArchiveGraph(_)
                | Self::StartRun(_)
                | Self::ResumeRun(_)
                | Self::CancelRun(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationGraphListRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationGraphListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationGraphListResponse {
    pub graphs: Vec<AutomationGraph>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationGraphCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationGraphCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationGraphUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationGraphUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationDefinitionUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationGraphDefinitionUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationSetStatusRequest {
    pub auth: RemoteAuthProof,
    pub graph_id: crate::ids::AutomationGraphId,
    pub status: AutomationGraphStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationArchiveRequest {
    pub auth: RemoteAuthProof,
    pub graph_id: crate::ids::AutomationGraphId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationGraphResponse {
    pub graph: AutomationGraph,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationRunListRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationRunListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationRunListResponse {
    pub runs: Vec<AutomationRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationStepListRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationRunStepListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationStepListResponse {
    pub steps: Vec<AutomationRunStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationRunStartRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationRunStartRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationRunResumeRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationRunResumeRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationRunCancelRequest {
    pub auth: RemoteAuthProof,
    pub request: AutomationRunCancelRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAutomationRunResponse {
    pub run: AutomationRun,
}

/// One authoritative Config Center read bundle.
///
/// The desktop Config Center used to issue roughly two dozen sequential reads
/// against a local runtime. Over Remote v2 that would become two dozen round
/// trips, so the authority assembles the bundle once and the client derives its
/// projections from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderManagementSnapshotRequest {
    pub auth: RemoteAuthProof,
    #[serde(flatten)]
    pub payload: ManagementSnapshotPayload,
}

/// The Config Center snapshot request without an auth proof.
///
/// Backend adapters inject their own device proof, so the shared payload keeps
/// the two fields the loader actually chooses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagementSnapshotPayload {
    pub default_scope: ProviderProfileDefaultScope,
    #[serde(default)]
    pub refresh_agent_versions: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderManagementSnapshotResponse {
    pub snapshot: RemoteProviderManagementSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProviderManagementSnapshot {
    pub agents: Vec<AgentSnapshotEntry>,
    pub catalog: AgentCatalogListResponse,
    pub profiles: Vec<ProviderProfile>,
    /// Every shared Provider Profile, with no Agent ownership.
    ///
    /// The global Providers page reads this list: a Profile appears once here
    /// no matter how many Agents bind it. `profiles` above stays for the
    /// compatibility window, because the Agent-scoped editor still edits it.
    #[serde(default)]
    pub model_provider_profiles: Vec<crate::ModelProviderProfile>,
    /// Every Agent binding, for the "used by these Agents" reverse lookup.
    #[serde(default)]
    pub agent_model_provider_bindings: Vec<crate::AgentModelProviderBinding>,
    /// Every reusable route, with its members in attempt order.
    ///
    /// The Agent route graph reads this: one gateway serves all of them, so the
    /// page draws one node and lists these beneath it.
    #[serde(default)]
    pub model_routes: Vec<crate::ModelRoute>,
    /// Which routes each Agent may use, default first.
    #[serde(default)]
    pub agent_model_route_bindings: Vec<crate::AgentModelRouteBinding>,
    /// The explicit unified default source rows, one per Agent and scope.
    ///
    /// Only stored rows are carried, not resolved fallbacks: a pre-migration
    /// authority still answers from the legacy defaults on its own read path,
    /// and the client must not invent a row the authority did not write.
    #[serde(default)]
    pub agent_model_source_defaults: Vec<crate::AgentModelSourceDefault>,
    pub native_import_preview: Option<ProviderNativeImportPreview>,
    pub acp_configs: Vec<RemoteAcpProfileConfigEntry>,
    pub agent_details: Vec<RemoteManagementAgentDetail>,
    pub mcp_servers: Vec<McpServer>,
    pub skills: Vec<Skill>,
    pub prompts: Vec<Prompt>,
    pub hooks: Vec<Hook>,
    pub health_summaries: Vec<ProviderHealthSummary>,
    pub capability_summaries: Vec<ProviderCapabilitySummary>,
    pub usage_summaries: Vec<ProviderUsageSummary>,
    pub native_exports: Vec<ProviderNativeExportRecordSummary>,
    pub scheduled: Vec<ScheduledTask>,
    pub scheduled_runs: Vec<ScheduledTaskRun>,
    pub scheduled_attention: Vec<ScheduledTaskAttentionSummary>,
    pub scheduled_audit: Vec<ScheduledTaskAuditRecord>,
    pub automation_graphs: Vec<AutomationGraph>,
    pub automation_runs: Vec<AutomationRun>,
    pub automation_steps: Vec<AutomationRunStep>,
    /// The local model gateway's settings, listener state, upstreams, Keys and
    /// Agent assignments. `None` when the authority has no gateway (a client
    /// connected to an older runtime).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_gateway: Option<crate::GatewaySnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAcpProfileConfigEntry {
    pub provider_profile_id: crate::ids::ProviderProfileId,
    pub config: AcpProviderConfig,
}

/// Per-Agent inputs the Config Center needs to build its provider projections.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteManagementAgentDetail {
    pub agent_id: AgentId,
    pub profiles: Vec<AgentModelProviderProfile>,
    pub default_profile_id: Option<crate::ids::ProviderProfileId>,
    pub runtime_profiles: Vec<AgentRuntimeProfile>,
    pub bindings: Vec<AgentModelProviderBinding>,
    /// Capability and preview entries in the same order the desktop builds
    /// them locally, so the client derivation stays identical.
    pub projections: Vec<RemoteAgentProjectionEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAgentProjectionEntry {
    pub runtime_profile_id: crate::ids::AgentRuntimeProfileId,
    pub binding_id: Option<crate::ids::AgentModelProviderBindingId>,
    pub capability: AgentProviderProjectionCapability,
    pub preview: Option<AgentProviderProjectionPreview>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteScheduledOperationKind {
    List,
    Create,
    Update,
    SetStatus,
    Delete,
    ListRuns,
    ListAttention,
    ListAudit,
    ClaimDue,
}

/// Scheduled-task management requests.
///
/// The authority owns the task store, so the Management Center's Scheduled
/// section reads and mutates it through these requests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteScheduledRequest {
    List(RemoteScheduledListRequest),
    Create(RemoteScheduledCreateRequest),
    Update(RemoteScheduledUpdateRequest),
    SetStatus(RemoteScheduledSetStatusRequest),
    Delete(RemoteScheduledDeleteRequest),
    ListRuns(RemoteScheduledRunListRequest),
    ListAttention(RemoteScheduledAttentionListRequest),
    ListAudit(RemoteScheduledAuditListRequest),
    ClaimDue(RemoteScheduledClaimDueRequest),
}

impl RemoteScheduledRequest {
    /// Whether the request only reads, so cancelling it part-way leaves
    /// nothing behind. The Remote gateway cancels only these when an RPC
    /// times out or its connection closes; every other request runs to
    /// completion. The match is exhaustive so a new request has to be
    /// classified here. When unsure, a request is not read-only: finishing it
    /// costs a worker, cutting it short could apply half a change.
    pub const fn is_read_only(&self) -> bool {
        match self {
            Self::List(_) | Self::ListRuns(_) | Self::ListAttention(_) | Self::ListAudit(_) => true,
            Self::Create(_)
            | Self::Update(_)
            | Self::SetStatus(_)
            | Self::Delete(_)
            | Self::ClaimDue(_) => false,
        }
    }

    pub const fn operation_kind(&self) -> RemoteScheduledOperationKind {
        match self {
            Self::List(_) => RemoteScheduledOperationKind::List,
            Self::Create(_) => RemoteScheduledOperationKind::Create,
            Self::Update(_) => RemoteScheduledOperationKind::Update,
            Self::SetStatus(_) => RemoteScheduledOperationKind::SetStatus,
            Self::Delete(_) => RemoteScheduledOperationKind::Delete,
            Self::ListRuns(_) => RemoteScheduledOperationKind::ListRuns,
            Self::ListAttention(_) => RemoteScheduledOperationKind::ListAttention,
            Self::ListAudit(_) => RemoteScheduledOperationKind::ListAudit,
            Self::ClaimDue(_) => RemoteScheduledOperationKind::ClaimDue,
        }
    }

    /// Whether the request mutates the authoritative task store.
    pub const fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::Create(_)
                | Self::Update(_)
                | Self::SetStatus(_)
                | Self::Delete(_)
                | Self::ClaimDue(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledListRequest {
    pub auth: RemoteAuthProof,
    pub request: ScheduledTaskListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledListResponse {
    pub tasks: Vec<ScheduledTask>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledCreateRequest {
    pub auth: RemoteAuthProof,
    pub request: ScheduledTaskCreateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledUpdateRequest {
    pub auth: RemoteAuthProof,
    pub request: ScheduledTaskUpdateRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledSetStatusRequest {
    pub auth: RemoteAuthProof,
    pub task_id: crate::ids::ScheduledTaskId,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledDeleteRequest {
    pub auth: RemoteAuthProof,
    pub task_id: crate::ids::ScheduledTaskId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledRunListRequest {
    pub auth: RemoteAuthProof,
    pub request: ScheduledTaskRunListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledRunListResponse {
    pub runs: Vec<ScheduledTaskRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledAttentionListRequest {
    pub auth: RemoteAuthProof,
    pub request: ScheduledTaskAttentionListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledAttentionListResponse {
    pub attention: Vec<ScheduledTaskAttentionSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledAuditListRequest {
    pub auth: RemoteAuthProof,
    pub request: ScheduledTaskAuditListRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledAuditListResponse {
    pub audit: Vec<ScheduledTaskAuditRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledClaimDueRequest {
    pub auth: RemoteAuthProof,
    pub task_id: crate::ids::ScheduledTaskId,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledTaskResponse {
    pub task: ScheduledTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledClaimDueResponse {
    pub run: Option<ScheduledTaskRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledDeleteResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRequestEnvelope {
    pub protocol_version: RemoteProtocolVersion,
    pub request_id: RequestId,
    pub correlation_id: Option<CorrelationId>,
    pub device_id: Option<DeviceId>,
    pub operation: RemoteOperationKind,
    pub created_at_ms: i64,
    pub payload: Option<JsonValue>,
}

impl RemoteRequestEnvelope {
    pub fn new(operation: RemoteOperationKind) -> Self {
        Self {
            protocol_version: RemoteProtocolVersion::foundation(),
            request_id: RequestId::new(),
            correlation_id: None,
            device_id: None,
            operation,
            created_at_ms: unix_timestamp_ms(),
            payload: None,
        }
    }

    pub fn with_payload(mut self, payload: JsonValue) -> Self {
        self.payload = Some(payload);
        self
    }

    pub fn with_correlation_id(mut self, correlation_id: CorrelationId) -> Self {
        self.correlation_id = Some(correlation_id);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteResponseEnvelope {
    pub protocol_version: RemoteProtocolVersion,
    pub request_id: RequestId,
    pub correlation_id: Option<CorrelationId>,
    pub status: RemoteEnvelopeStatus,
    pub payload: Option<JsonValue>,
    pub error: Option<VibexError>,
    pub completed_at_ms: i64,
}

impl RemoteResponseEnvelope {
    pub fn ok(
        request_id: RequestId,
        correlation_id: Option<CorrelationId>,
        payload: JsonValue,
    ) -> Self {
        Self {
            protocol_version: RemoteProtocolVersion::foundation(),
            request_id,
            correlation_id,
            status: RemoteEnvelopeStatus::Ok,
            payload: Some(payload),
            error: None,
            completed_at_ms: unix_timestamp_ms(),
        }
    }

    pub fn error(
        request_id: RequestId,
        correlation_id: Option<CorrelationId>,
        mut error: VibexError,
    ) -> Self {
        if let Some(correlation_id) = correlation_id.clone() {
            error = error.with_correlation_id(correlation_id);
        }

        Self {
            protocol_version: RemoteProtocolVersion::foundation(),
            request_id,
            correlation_id,
            status: RemoteEnvelopeStatus::Error,
            payload: None,
            error: Some(error),
            completed_at_ms: unix_timestamp_ms(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteLiveEventChannel {
    System,
    AgentSession,
    Terminal,
    Git,
    Provider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLiveEventEnvelope {
    pub protocol_version: RemoteProtocolVersion,
    pub event_id: EventId,
    pub correlation_id: Option<CorrelationId>,
    pub channel: RemoteLiveEventChannel,
    pub sequence: u64,
    pub payload: Option<JsonValue>,
    pub emitted_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCatchUpCursor {
    pub channel: RemoteLiveEventChannel,
    pub after_sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCatchUpRequest {
    pub cursors: Vec<RemoteCatchUpCursor>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCatchUpResponse {
    pub events: Vec<RemoteLiveEventEnvelope>,
    pub next_cursors: Vec<RemoteCatchUpCursor>,
    pub compacted: bool,
}

// ---------------------------------------------------------------------------
// Sidebar organization
// ---------------------------------------------------------------------------
//
// The Desktop owns the sidebar tree — folders, nesting, ordering, and the
// collapsed/pinned flags. These are the wire mirrors of that state so a paired
// compact client can render the same shape the user arranged on the Desktop,
// and can move items without inventing a second source of truth.

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSidebarItemKind {
    Folder,
    Project,
    Session,
    /// A session group row. A group is a leaf in the organization tree: it may
    /// sit inside a folder, but nothing sits inside it.
    Group,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarItemRef {
    pub kind: RemoteSidebarItemKind,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarFolder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub project_id: Option<String>,
    /// When present, the folder belongs to one workspace/worktree within the
    /// project. `None` keeps the legacy project-level folder behavior.
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub auto_archive_after_days: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarPlacement {
    pub item: RemoteSidebarItemRef,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
}

/// One session group as a compact client needs to draw its sidebar row.
///
/// The group's pane split tree stays on the Desktop: a compact client shows the
/// stacked agent avatars, the name and the member list, and opens one session at
/// a time. Sending the layout would describe a composition the client cannot
/// render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSessionGroup {
    pub id: String,
    pub name: String,
    pub project_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub member_session_ids: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub auto_continue: Option<bool>,
}

/// Where a managed Worktree stands, as the holder publishes it.
///
/// The Desktop's own display state is a model type; this is the wire's copy of
/// it, so a compact client can say that a Worktree is merging, ready, or stuck
/// without depending on the model crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteWorktreeLifecycle {
    Working,
    Reviewing,
    Ready,
    Queued,
    Merging,
    NeedsResolution,
    Aborting,
    Archiving,
    Archived,
    Restoring,
    Discarding,
    Discarded,
    Failed,
    NeedsAttention,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarOrganizationSnapshot {
    /// Bumped by the Desktop on every accepted change so a client can tell a
    /// stale snapshot from a current one without diffing the whole tree.
    pub revision: u64,
    pub folders: Vec<RemoteSidebarFolder>,
    #[serde(default)]
    pub groups: Vec<RemoteSessionGroup>,
    pub placements: Vec<RemoteSidebarPlacement>,
    #[serde(default)]
    pub collapsed_folder_ids: Vec<String>,
    #[serde(default)]
    pub collapsed_group_ids: Vec<String>,
    #[serde(default)]
    pub collapsed_project_ids: Vec<String>,
    #[serde(default)]
    pub collapsed_workspace_ids: Vec<String>,
    #[serde(default)]
    pub pinned_session_ids: Vec<String>,
    #[serde(default)]
    pub session_order: Vec<String>,
    /// Wall-clock (ms) of the last manual session arrangement on the Desktop.
    /// Sessions in `session_order` active after this anchor sort by recency
    /// instead of their manual position. Older servers omit the field and
    /// clients must treat it as `0` (every entry sorts by recency).
    #[serde(default)]
    pub session_order_anchored_at_ms: i64,
    /// The persisted Desktop hierarchy selector. Older servers omit this and
    /// compact clients must keep using Compact as the compatibility default.
    #[serde(default)]
    pub hierarchy_mode: RemoteSidebarHierarchyMode,
    #[serde(default)]
    pub project_order: Vec<String>,
    #[serde(default)]
    pub workspace_order: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub project_appearances: std::collections::BTreeMap<String, RemoteSidebarProjectAppearance>,
    #[serde(default)]
    pub worktree_titles: std::collections::BTreeMap<String, String>,
    /// Where each managed Worktree stands, by workspace id. Live state rather
    /// than arrangement: it describes what the holder's git layer is doing, and
    /// a client draws it instead of asking for a second round trip.
    #[serde(default)]
    pub worktree_lifecycle: std::collections::BTreeMap<String, RemoteWorktreeLifecycle>,
    #[serde(default)]
    pub project_new_session_locations:
        std::collections::BTreeMap<String, RemoteSidebarNewSessionLocation>,
    /// Whether auto-continue is the default for every project, including
    /// projects created later. Per-project ids and session overrides layer on
    /// top of it, so a client that only reads this flag still knows the
    /// default a session created there will start with.
    #[serde(default)]
    pub auto_continue_default_enabled: bool,
    /// Projects explicitly opted out while the global default is on.
    #[serde(default)]
    pub auto_continue_disabled_project_ids: Vec<String>,
    #[serde(default)]
    pub auto_continue_project_ids: Vec<String>,
    #[serde(default)]
    pub auto_continue_session_overrides: std::collections::BTreeMap<String, bool>,
    #[serde(default)]
    pub auto_continue_session_ids: Vec<String>,
    /// Sessions whose auto-continue is suspended by an explicit user action on
    /// the Desktop. Compacts clients only render the paused badge; the
    /// preference itself stays authoritative in `autoContinueSessionOverrides`.
    #[serde(default)]
    pub auto_continue_paused_session_ids: Vec<String>,
    #[serde(default)]
    pub unread_session_ids: Vec<String>,
    /// The messages the Desktop is holding for a later hour. A schedule is the
    /// reader's own instruction and outlives the window that took it, so it
    /// travels with the rest of the per-session marks: a client that is not the
    /// one doing the waiting still has to show that a session is waiting, and
    /// say what it is waiting to send.
    #[serde(default)]
    pub scheduled_sends: Vec<RemoteScheduledSend>,
    /// The holder's whole pre-send queue, in the order it will be sent.
    ///
    /// A schedule is only the subset of this that carries an hour. The rest of
    /// it — the messages waiting for a turn to end — is the same kind of fact:
    /// the reader wrote them ahead, and a client that cannot see them shows an
    /// empty queue for a session the holder has three messages for. Publishing
    /// the whole list is what lets a client draw the queue the holder is
    /// actually holding instead of keeping a second one beside it.
    #[serde(default)]
    pub queued_sends: Vec<RemoteQueuedSend>,
    /// Sessions whose queue the reader has paused.
    ///
    /// A pause decides *when* the holder's own queue advances, so it belongs to
    /// the holder and travels with the queue it governs: a client that could
    /// only see the messages would draw a queue waiting for a reason it cannot
    /// name, and a client that set a pause only for itself could not lift one.
    #[serde(default)]
    pub paused_queue_session_ids: Vec<String>,
    /// Sessions whose queue releases messages only when the reader says so.
    ///
    /// The send mode is a preference about the whole queue, not about one
    /// message, and the queue it governs is the holder's. A client renders and
    /// sets it; the holder is what acts on it.
    #[serde(default)]
    pub manual_queue_session_ids: Vec<String>,
    /// Whether the Desktop host currently has the Vibex Bot feature enabled
    /// (`developer.vibex_bot_beta`). Compact clients mirror this gate and hide
    /// Bot surfaces when false.
    #[serde(default)]
    pub vibex_bot_enabled: bool,
    /// Whether the Desktop host currently has the Repo Hub feature enabled
    /// (`developer.repo_hub_beta`). Compact clients mirror this gate and hide
    /// Repo Hub entry points when false.
    #[serde(default)]
    pub repo_hub_enabled: bool,
    /// Whether the Desktop host currently has the Workflows experimental
    /// feature enabled (`developer.workflows_beta`). Compact clients mirror
    /// this gate and hide Workflows entry points when false.
    #[serde(default)]
    pub workflows_enabled: bool,
    /// Session ids attached to a parent conversation as side chats.
    ///
    /// Side chats belong to their parent session rather than the top-level
    /// sidebar or mobile session list; carrying their ids here also protects
    /// mirrors and compact clients against stale caches or older hosts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub side_chat_session_ids: Vec<String>,
    /// Mapping from side-chat session id to its parent main session id.
    ///
    /// Allows compact clients and mirrors to resolve a side-chat reference back
    /// to its parent main conversation instead of mounting the side chat as a
    /// standalone session.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub side_chat_parents: std::collections::BTreeMap<String, String>,
    /// Active built-in control tools (embedded browser, computer use, phone
    /// control) currently being driven by each session on the host.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub active_control_tools: std::collections::BTreeMap<String, Vec<crate::AgentBuiltinTool>>,
    /// Pinned Bot & Group Room keys (`"bot:{bot_id}"`, `"room:{room_id}"`)
    /// rendered in the Favorites Showcase at the top of the Bot sidebar, in
    /// user-pinned order. Mirrors Desktop's `ui_state.bot_sidebar.pinned_keys`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_pinned_keys: Vec<String>,
    /// User-defined collapsible Bot sidebar groups, in user display order.
    /// Mirrors Desktop's `ui_state.bot_sidebar.groups`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_custom_groups: Vec<RemoteBotSidebarGroup>,
    /// Assignment from Bot id -> custom Bot sidebar group id.
    /// Mirrors Desktop's `ui_state.bot_sidebar.bot_group_assignments`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub bot_group_assignments: std::collections::BTreeMap<String, String>,
    /// Short per-Bot display tags (max 24 chars), keyed by Bot id.
    /// Mirrors Desktop's `ui_state.bot_sidebar.bot_tags`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub bot_tags: std::collections::BTreeMap<String, String>,
    /// True when the publishing host populates authoritative Bot sidebar
    /// organization fields (`bot_pinned_keys`, `bot_custom_groups`,
    /// `bot_group_assignments`, `bot_tags`). Older hosts omit this field
    /// (`false`), allowing clients to distinguish "host genuinely has empty
    /// Bot organization" from "older host does not publish Bot organization".
    #[serde(default)]
    pub bot_sidebar_synced: bool,
}

/// One user-defined collapsible group in the Bots sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBotSidebarGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}

/// One message in the holder's pre-send queue, as the holder publishes it.
///
/// The fields the holder sends with it — the runtime selection, a command
/// invocation — are deliberately absent: a client is describing a queue it did
/// not build, and a message it hands back is addressed by its id. Only what a
/// row has to draw, and what an edit has to carry, travels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteQueuedSend {
    /// The holder's own queue entry, which is what an edit, a removal, or a
    /// deadline addresses. Ids are unique within one queue.
    pub message_id: u64,
    pub session_id: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub mentions: Vec<VibexUseMention>,
    /// The local deadline of a scheduled message. `None` is an ordinary queued
    /// message that only waits for its session to be ready.
    #[serde(default)]
    pub scheduled_at_ms: Option<i64>,
    /// Optional explicit runtime selection bound to this queued message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
}

/// One message a client armed for a later hour.
///
/// The deadline is absolute (milliseconds since the epoch, in the reader's own
/// local time), exactly as the holder's own queue stores it: a countdown would
/// have to be re-based by every reader, and two clients counting down from one
/// number would disagree about the hour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteScheduledSend {
    pub session_id: String,
    /// The holder's own queue entry, which is what an edit or a cancellation
    /// addresses. Ids are unique within one queue, not across clients: a
    /// mutation names the session as well.
    pub message_id: u64,
    /// What the message says, so a row can borrow the words as the session's
    /// name and a session page can show what is waiting.
    pub text: String,
    /// What it will send with it. A row that borrows the message's words as the
    /// session's name reads these too: a message whose text is empty is named by
    /// its first attachment on the holder, and a client that could not see them
    /// would name the session differently from the shell that queued it.
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    pub scheduled_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSidebarHierarchyMode {
    Detailed,
    #[default]
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSidebarNewSessionLocation {
    NewWorktree,
    #[default]
    CurrentCheckout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarProjectAppearance {
    #[serde(default)]
    pub logo: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub custom_logo_file: Option<String>,
}

/// Where a move drops its payload relative to an anchor item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSidebarDropPosition {
    Before,
    After,
    Into,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum RemoteSidebarOrganizationMutation {
    /// Drag and drop: reparent and/or reorder `items` around `anchor`. A `None`
    /// anchor appends to the end of the scope root.
    MoveItems {
        items: Vec<RemoteSidebarItemRef>,
        #[serde(default)]
        anchor: Option<RemoteSidebarItemRef>,
        position: RemoteSidebarDropPosition,
        /// Scope the move to a project subtree; `None` is the sidebar root.
        #[serde(default)]
        project_id: Option<String>,
    },
    /// Drag and drop managed Worktree rows within one project's workspace list.
    /// Workspaces are not organization items, so their order travels separately
    /// from the folder/session placement tree.
    MoveWorkspaces {
        project_id: String,
        workspace_ids: Vec<String>,
        #[serde(default)]
        anchor_workspace_id: Option<String>,
        position: RemoteSidebarDropPosition,
    },
    CreateFolder {
        name: String,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        workspace_id: Option<String>,
        #[serde(default)]
        parent_folder_id: Option<String>,
    },
    RenameFolder {
        folder_id: String,
        name: String,
    },
    DeleteFolder {
        folder_id: String,
    },
    /// Archives a project-scoped folder together with its nested subfolders,
    /// session groups, and sessions. Root-level folders (without `project_id`)
    /// are rejected.
    ArchiveFolder {
        folder_id: String,
    },
    SetFolderCollapsed {
        folder_id: String,
        collapsed: bool,
    },
    /// The window after which a folder archives its own sessions. `None` turns
    /// the window off. A project carries one window at a time, so setting one
    /// clears it from that folder's siblings.
    SetFolderAutoArchive {
        folder_id: String,
        days: Option<u8>,
    },
    SetProjectCollapsed {
        project_id: String,
        collapsed: bool,
    },
    SetWorkspaceCollapsed {
        workspace_id: String,
        collapsed: bool,
    },
    SetSessionPinned {
        session_id: String,
        pinned: bool,
    },
    /// Pins or unpins a Bot (`"bot:{bot_id}"`) or Group Room (`"room:{room_id}"`)
    /// in the Bot sidebar's top Favorites Showcase.
    SetBotPinned {
        key: String,
        pinned: bool,
    },
    /// Creates a new user-defined collapsible Bot sidebar group.
    CreateBotGroup {
        name: String,
    },
    /// Renames an existing Bot sidebar group.
    RenameBotGroup {
        group_id: String,
        name: String,
    },
    /// Deletes a Bot sidebar group (dissolves the group; member Bots stay intact).
    DeleteBotGroup {
        group_id: String,
    },
    /// Expands or collapses a Bot sidebar group.
    SetBotGroupCollapsed {
        group_id: String,
        collapsed: bool,
    },
    /// Moves a Bot sidebar group up (`delta < 0`) or down (`delta > 0`).
    MoveBotGroup {
        group_id: String,
        delta: i32,
    },
    /// Assigns a Bot to a custom group (`Some(group_id)`) or removes it (`None`).
    AssignBotGroup {
        bot_id: String,
        #[serde(default)]
        group_id: Option<String>,
    },
    /// Sets (`Some(tag)`) or clears (`None`) a short custom display tag on a Bot.
    SetBotTag {
        bot_id: String,
        #[serde(default)]
        tag: Option<String>,
    },
    SetSessionAutoContinue {
        session_id: String,
        enabled: bool,
    },
    /// Queues a message the holder will send at a later hour.
    ///
    /// The holder's own queue is what waits, so the message outlives the client
    /// that asked for it: a phone that goes away leaves the send behind, and the
    /// deadline is absolute for the same reason the queue's own is — a countdown
    /// would have to be re-based by every reader.
    EnqueueScheduledSend {
        session_id: String,
        text: String,
        #[serde(default)]
        attachments: Vec<MessageAttachment>,
        #[serde(default)]
        mentions: Vec<VibexUseMention>,
        scheduled_at_ms: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desired_runtime: Option<SessionRuntimeSelection>,
    },
    /// Suspends or lifts the automatic continuation of the listed sessions.
    ///
    /// The Desktop suspends this itself when the reader stops a turn, so a
    /// client mostly lifts the suspension — but the two are one state, and a
    /// client that can lift it can set it.
    SetSessionAutoContinuePaused {
        session_ids: Vec<String>,
        paused: bool,
    },
    /// Creates a group from existing sessions. Every member must belong to
    /// `workspace_id`; the Desktop rejects members from another Worktree.
    CreateGroup {
        name: String,
        project_id: String,
        workspace_id: String,
        member_session_ids: Vec<String>,
        #[serde(default)]
        parent_folder_id: Option<String>,
    },
    RenameGroup {
        group_id: String,
        name: String,
    },
    /// Dissolves a group. The member sessions stay; only the group row goes.
    DeleteGroup {
        group_id: String,
    },
    /// Archives a session group together with all of its member sessions.
    ArchiveGroup {
        group_id: String,
    },
    /// Replaces a group's membership. An empty list dissolves the group.
    SetGroupMembers {
        group_id: String,
        session_ids: Vec<String>,
    },
    SetGroupCollapsed {
        group_id: String,
        collapsed: bool,
    },
    SetGroupPinned {
        group_id: String,
        pinned: bool,
    },
    SetGroupAutoContinue {
        group_id: String,
        enabled: bool,
    },
    SetWorktreeTitle {
        workspace_id: String,
        title: String,
    },
    SetHierarchyMode {
        mode: RemoteSidebarHierarchyMode,
    },
    /// Where a project's new sessions start by default.
    ///
    /// The preference is the reader's, not the project's, so it lives with the
    /// rest of the sidebar arrangement rather than in the repository. A client
    /// that can only read it is stuck with whatever the desktop last chose.
    SetProjectNewSessionLocation {
        project_id: String,
        location: RemoteSidebarNewSessionLocation,
    },
    /// Move the hour a queued message waits for, or take it away.
    ///
    /// The message itself belongs to the holder's queue — this changes only
    /// when it goes out, which is why it is a mutation of the shared marks
    /// rather than a second way to send. `None` leaves the message queued and
    /// no longer scheduled: it goes out when its session is next ready, which
    /// is what cancelling a deadline means.
    SetScheduledSend {
        session_id: String,
        message_id: u64,
        #[serde(default)]
        scheduled_at_ms: Option<i64>,
    },
    /// Set or clear the unread mark on sessions another client has seen.
    ///
    /// "Unread" is not durability: the authority keeps it in memory, so the
    /// mark moves only when a client says so. Both directions travel here
    /// because they are one fact seen from two seats:
    ///
    /// * a client that opens a session sends `unread: false`, so the Desktop
    ///   stops badging a session the reader has read;
    /// * a client that receives a finished answer for a session nobody is
    ///   looking at sends `unread: true`, so the Desktop badges a session the
    ///   reader has something new in — the same dot the reading client drew.
    ///
    /// One boolean rather than two mutations because a mark is a value, not an
    /// event: two clients racing to read and to be notified would otherwise
    /// resolve in arrival order, and the last writer's intent is the truth
    /// either way. Setting an id the authority already holds (or clearing one
    /// it does not) is a harmless no-op, which is what makes a retry after a
    /// reconnect safe.
    SetSessionsUnread {
        session_ids: Vec<String>,
        unread: bool,
    },
    /// Rewrites one message the holder is holding, in place.
    ///
    /// An edit is a change to what the message says, never to when it goes out:
    /// a message that carried a deadline keeps it, because editing words is not
    /// an instruction about the hour. A client that wants both sends
    /// `SetQueuedSendSchedule` as well, which is the same pair the Desktop's own
    /// editor writes.
    SetQueuedSend {
        session_id: String,
        message_id: u64,
        text: String,
        #[serde(default)]
        attachments: Vec<MessageAttachment>,
        #[serde(default)]
        mentions: Vec<VibexUseMention>,
    },
    /// Drops one message from the holder's queue.
    ///
    /// The entry never reaches the authority, so removing it is a change to the
    /// holder's own list rather than a cancellation of anything in flight. A
    /// message already dispatched is no longer in the queue, and removing it is
    /// a no-op rather than an error: the reader asked for it to be gone, and it
    /// is.
    RemoveQueuedSend {
        session_id: String,
        message_id: u64,
    },
    /// Holds, or releases, one session's queue.
    ///
    /// A pause is the reader's own decision to stop the queue advancing, so it
    /// is the holder's state that moves — the messages behind it stay exactly
    /// where they are, and resuming re-evaluates the head immediately rather
    /// than waiting for the next event that would have released it.
    SetQueuePaused {
        session_id: String,
        paused: bool,
    },
    /// Switches one session's queue between automatic and manual sending.
    ///
    /// In manual mode the holder still holds every message, but it releases
    /// only the one the reader sends now: switching back to automatic is itself
    /// the instruction to release whatever is at the head.
    SetQueueManual {
        session_id: String,
        manual: bool,
    },
    /// Hands one prompt to the holder's queue instead of sending it now.
    ///
    /// This is what a compact client writes when the reader sends during a live
    /// turn: it has no queue of its own to hold the message in, and the holder
    /// is the one that will release it. The holder decides where it goes —
    /// behind everything already waiting for that session — because the queue's
    /// order is the holder's to keep.
    EnqueueQueuedSend {
        session_id: String,
        text: String,
        #[serde(default)]
        attachments: Vec<MessageAttachment>,
        #[serde(default)]
        mentions: Vec<VibexUseMention>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desired_runtime: Option<SessionRuntimeSelection>,
    },
    /// Moves one session's queued message to a new position among that
    /// session's messages.
    ///
    /// The holder's queue is one ordered list across sessions, so the position
    /// is expressed inside the session's own block rather than across the whole
    /// list: a client dragging a row in one session's panel must not resequence
    /// another session's messages, which it was never shown.
    MoveQueuedSend {
        session_id: String,
        message_id: u64,
        /// The entry it lands before, or `None` for the end of that session's
        /// block.
        #[serde(default)]
        before_message_id: Option<u64>,
    },
    /// Releases one queued message ahead of the turn holding it back.
    ///
    /// This is the reader's own instruction about a single message, so the
    /// holder promotes it and dispatches it as an explicit send — the one
    /// gesture allowed to overtake the queue. A turn that is still running is
    /// stopped first, because a message cannot be submitted into a live turn
    /// over this wire; the message then goes as that turn's resend.
    SendQueuedSendNow {
        session_id: String,
        message_id: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarOrganizationRequest {
    pub auth: RemoteAuthProof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarOrganizationMutateRequest {
    pub auth: RemoteAuthProof,
    pub mutation: RemoteSidebarOrganizationMutation,
    /// Snapshot revision the client rendered when the user acted. The Desktop
    /// rejects the mutation when it no longer matches, so a stale drag cannot
    /// reorder a tree the user has since changed elsewhere.
    #[serde(default)]
    pub expected_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSidebarOrganizationResponse {
    pub snapshot: RemoteSidebarOrganizationSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteHealthState {
    Ok,
    Disabled,
    Degraded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHealthStatus {
    pub status: RemoteHealthState,
    pub protocol_version: RemoteProtocolVersion,
    pub service_name: String,
    pub checked_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServiceInfo {
    pub service_name: String,
    pub server_version: String,
    pub protocol_version: RemoteProtocolVersion,
    pub capabilities: RemoteCapabilitySummary,
    pub remote_enabled: bool,
    pub bind_addr: String,
    pub public_listener_enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentId, ModelCanonicalIdLookup, ModelCanonicalIdsRequest, ProviderProfileId,
        RuntimeSelectionInteraction, RuntimeSwitchId, SessionRuntimeSelection, WorkspaceMode,
    };

    #[test]
    fn request_envelope_round_trips_payload_and_correlation() {
        let correlation_id = CorrelationId::new();
        let request = RemoteRequestEnvelope::new(RemoteOperationKind::Handshake)
            .with_correlation_id(correlation_id.clone())
            .with_payload(serde_json::json!({"clientName": "web"}));

        let encoded = serde_json::to_string(&request).unwrap();
        let decoded: RemoteRequestEnvelope = serde_json::from_str(&encoded).unwrap();

        assert_eq!(decoded.operation, RemoteOperationKind::Handshake);
        assert_eq!(decoded.correlation_id, Some(correlation_id));
        assert_eq!(decoded.payload.unwrap()["clientName"], "web");
    }

    #[test]
    fn gateway_request_list_query_round_trips_and_defaults_for_old_clients() {
        let device_id = DeviceId::new();
        let request = RemoteModelGatewayRequestListRequest {
            auth: RemoteAuthProof {
                device_id: device_id.clone(),
                auth_token: "token".to_string(),
            },
            query: crate::GatewayRequestQuery::default()
                .with_limit(25)
                .after(crate::GatewayRequestCursor::new(1_000, RequestId::new())),
        };
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["query"]["limit"], 25);
        assert_eq!(encoded["query"]["before"]["createdAtMs"], 1_000);

        let old_client: RemoteModelGatewayRequestListRequest =
            serde_json::from_value(serde_json::json!({
                "auth": {
                    "deviceId": device_id,
                    "authToken": "token"
                }
            }))
            .unwrap();
        assert_eq!(old_client.query, crate::GatewayRequestQuery::default());
    }

    #[test]
    fn response_envelope_preserves_correlation_in_error() {
        let request_id = RequestId::new();
        let correlation_id = CorrelationId::new();
        let response = RemoteResponseEnvelope::error(
            request_id.clone(),
            Some(correlation_id.clone()),
            VibexError::capability("remote_unsupported_operation", "operation is not supported"),
        );

        let error = response.error.unwrap();
        assert_eq!(response.request_id, request_id);
        assert_eq!(response.status, RemoteEnvelopeStatus::Error);
        assert_eq!(error.code, "remote_unsupported_operation");
        assert_eq!(error.correlation_id, Some(correlation_id));
    }

    #[test]
    fn legacy_capabilities_default_new_runtime_features_to_unsupported() {
        let capabilities: RemoteCapabilitySummary = serde_json::from_value(serde_json::json!({
            "protocolVersion": { "major": 0, "minor": 4 },
            "supportsPairing": true,
            "supportsAuth": true,
            "supportsCatchUp": true,
            "supportsAgentSessions": true,
            "supportsWorkspaceFiles": false,
            "supportsGit": false,
            "supportsTerminal": false,
            "supportsProviderSettings": false,
            "liveEventChannels": ["system", "agent_session"]
        }))
        .unwrap();

        assert!(!capabilities.supports_runtime_lifecycle);
        assert!(!capabilities.supports_seamless_runtime_selection);
    }

    #[test]
    fn device_and_audit_contracts_serialize_with_stable_variants() {
        let device = RemoteDeviceDetail {
            device_id: DeviceId::new(),
            display_name: "Phone".to_string(),
            public_key: Some("public-key".to_string()),
            grant_revision: 1,
            permission_level: RemoteDevicePermissionLevel::ApproveOnly,
            status: RemoteDeviceStatus::Active,
            paired_at_ms: Some(1),
            last_seen_at_ms: Some(2),
            revoked_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let audit = RemoteAuditRecord {
            audit_id: RequestId::new(),
            device_id: Some(device.device_id.clone()),
            action: RemoteAuditAction::PermissionDenied,
            target_kind: RemoteAuditTargetKind::Git,
            target_id: Some("git_status".to_string()),
            outcome: RemoteAuditOutcome::Denied,
            redacted_summary: "Denied Git mutation".to_string(),
            request_id: None,
            correlation_id: None,
            created_at_ms: 3,
            event_count: 1,
        };

        let device_json = serde_json::to_value(&device).unwrap();
        let audit_json = serde_json::to_value(&audit).unwrap();

        assert_eq!(device_json["permissionLevel"], "approve_only");
        assert_eq!(device_json["status"], "active");
        assert_eq!(audit_json["action"], "permission_denied");
        assert_eq!(audit_json["targetKind"], "git");
        // A single event keeps the record's original wire shape, and a record
        // from a peer that predates the count reads as one event.
        assert!(audit_json.get("eventCount").is_none());
        let decoded: RemoteAuditRecord = serde_json::from_value(audit_json).unwrap();
        assert_eq!(decoded.event_count, 1);
        let aggregated = RemoteAuditRecord {
            event_count: 42,
            ..audit
        };
        let aggregated_json = serde_json::to_value(&aggregated).unwrap();
        assert_eq!(aggregated_json["eventCount"], 42);
        assert_eq!(
            serde_json::from_value::<RemoteAuditRecord>(aggregated_json).unwrap(),
            aggregated
        );
    }

    #[test]
    fn remote_agent_request_serializes_with_stable_tag_and_auth_boundary() {
        let session_id = VibexSessionId::new();
        let request = RemoteAgentRequest::FetchTimeline(RemoteAgentTimelineFetchRequest {
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "auth-token-returned-once".to_string(),
            },
            request: FetchTimelineRequest {
                session_id,
                after_sequence: Some(3),
                before_sequence: None,
                limit: 20,
                max_turns: None,
                max_bytes: None,
            },
        });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteAgentOperationKind::FetchTimeline
        );
        assert_eq!(json["type"], "fetch_timeline");
        assert_eq!(json["data"]["request"]["afterSequence"], 3);
        assert_eq!(
            json["data"]["auth"]["authToken"],
            "auth-token-returned-once"
        );
        assert!(!format!("{request:?}").contains("auth-token-returned-once"));
    }

    /// The turn index read is its own operation, tagged like the rest.
    ///
    /// A client that only knows the window read asks for the index by name; the
    /// tag is what the desktop answers, so it is frozen here rather than being
    /// derived from the request's shape.
    #[test]
    fn remote_turn_index_fetch_serializes_with_a_stable_tag() {
        let request = RemoteAgentRequest::FetchTurnIndex(RemoteAgentTurnIndexFetchRequest {
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "turn-index-token".to_string(),
            },
            request: FetchTurnIndexRequest {
                session_id: VibexSessionId::new(),
                before_sequence: Some(42),
                limit: 500,
            },
        });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteAgentOperationKind::FetchTurnIndex
        );
        assert_eq!(json["type"], "fetch_turn_index");
        assert_eq!(json["data"]["request"]["beforeSequence"], 42);
        assert_eq!(json["data"]["request"]["limit"], 500);
        assert_eq!(json["data"]["auth"]["authToken"], "turn-index-token");
        assert!(!format!("{request:?}").contains("turn-index-token"));

        let older = serde_json::to_value(RemoteAgentRequest::FetchTurnIndex(
            RemoteAgentTurnIndexFetchRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "token".to_string(),
                },
                request: FetchTurnIndexRequest {
                    session_id: VibexSessionId::new(),
                    before_sequence: None,
                    limit: 500,
                },
            },
        ))
        .unwrap();
        // A newest page carries no cursor at all rather than a null one.
        assert!(older["data"]["request"].get("beforeSequence").is_none());
    }

    #[test]
    fn remote_model_canonical_ids_uses_a_stable_tag_and_operation_kind() {
        let request = RemoteProviderRequest::ModelCanonicalIds(RemoteModelCanonicalIdsRequest {
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "canonical-id-token".to_string(),
            },
            request: ModelCanonicalIdsRequest {
                models: vec![ModelCanonicalIdLookup {
                    provider_id: "deepseek".to_string(),
                    model_id: "deepseek-chat".to_string(),
                }],
            },
        });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteProviderOperationKind::ModelCanonicalIds
        );
        assert_eq!(json["type"], "model_canonical_ids");
        assert_eq!(
            json["data"]["request"]["models"][0]["providerId"],
            "deepseek"
        );
        assert!(!format!("{request:?}").contains("canonical-id-token"));
    }

    #[test]
    fn remote_agent_session_mutations_use_stable_tags_and_operation_kinds() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "session-mutation-token".to_string(),
        };
        let session_id = VibexSessionId::new();
        let requests = [
            (
                RemoteAgentRequest::CreateSession(RemoteAgentCreateSessionRequest {
                    auth: auth.clone(),
                    request: CreateAgentSessionRequest {
                        session_id: None,
                        defer_runtime_materialization: false,
                        runtime: SessionRuntimeSelection::provider(
                            AgentId::parse("codex").unwrap(),
                            ProviderProfileId::new(),
                            "gpt-5",
                        ),
                        workspace_root: "/published/workspace".to_string(),
                        workspace_mode: WorkspaceMode::CurrentCheckout,
                        title: Some("Mobile session".to_string()),
                        safety: None,
                        tools: Default::default(),
                        side_chat_parent_session_id: None,
                    },
                }),
                RemoteAgentOperationKind::CreateSession,
                "create_session",
            ),
            (
                RemoteAgentRequest::CreateTerminalSession(
                    RemoteAgentCreateTerminalSessionRequest {
                        auth: auth.clone(),
                        request: crate::CreateTerminalSessionRequest {
                            session_id: None,
                            agent_id: AgentId::parse("codex").unwrap(),
                            workspace_root: "/published/workspace".to_string(),
                            workspace_mode: WorkspaceMode::CurrentCheckout,
                            title: Some("Remote terminal session".to_string()),
                            safety: None,
                            args: vec!["--model".to_string(), "gpt-5".to_string()],
                            first_prompt: Some("Check status".to_string()),
                            provider_profile_id: None,
                            tools: Default::default(),
                            rows: 24,
                            cols: 100,
                        },
                    },
                ),
                RemoteAgentOperationKind::CreateTerminalSession,
                "create_terminal_session",
            ),
            (
                RemoteAgentRequest::RenameSession(RemoteAgentRenameSessionRequest {
                    auth: auth.clone(),
                    request: RenameAgentSessionRequest {
                        session_id: session_id.clone(),
                        title: "Renamed".to_string(),
                    },
                }),
                RemoteAgentOperationKind::RenameSession,
                "rename_session",
            ),
            (
                RemoteAgentRequest::ArchiveSession(RemoteAgentSessionActionRequest {
                    auth: auth.clone(),
                    session_id: session_id.clone(),
                }),
                RemoteAgentOperationKind::ArchiveSession,
                "archive_session",
            ),
            (
                RemoteAgentRequest::DeleteSession(RemoteAgentSessionActionRequest {
                    auth: auth.clone(),
                    session_id: session_id.clone(),
                }),
                RemoteAgentOperationKind::DeleteSession,
                "delete_session",
            ),
            (
                RemoteAgentRequest::RestartTerminalSession(RemoteAgentSessionActionRequest {
                    auth,
                    session_id,
                }),
                RemoteAgentOperationKind::RestartTerminalSession,
                "restart_terminal_session",
            ),
        ];

        for (request, operation, tag) in requests {
            assert_eq!(request.operation_kind(), operation);
            let value = serde_json::to_value(&request).unwrap();
            assert_eq!(value["type"], tag);
            let decoded: RemoteAgentRequest = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, request);
            assert!(!format!("{request:?}").contains("session-mutation-token"));
        }
    }

    #[test]
    fn timeline_settings_and_fork_requests_use_stable_tags() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "timeline-settings-token".to_string(),
        };
        let fork = RemoteAgentRequest::ForkSession(RemoteAgentForkSessionRequest {
            auth: auth.clone(),
            request: ForkAgentSessionRequest {
                source_session_id: VibexSessionId::new(),
                through_sequence: 12,
                expected_source_end_sequence: Some(12),
            },
        });
        let settings = RemoteAgentRequest::GetTimelineDisplaySettings(
            RemoteAgentTimelineDisplaySettingsRequest { auth: auth.clone() },
        );
        let composer_draft =
            RemoteAgentRequest::GetComposerDraft(RemoteAgentComposerDraftRequest {
                auth,
                session_id: VibexSessionId::new(),
            });

        let fork_json = serde_json::to_value(&fork).unwrap();
        assert_eq!(fork.operation_kind(), RemoteAgentOperationKind::ForkSession);
        assert_eq!(fork_json["type"], "fork_session");
        assert_eq!(fork_json["data"]["request"]["throughSequence"], 12);
        assert!(!format!("{fork:?}").contains("timeline-settings-token"));

        let settings_json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            settings.operation_kind(),
            RemoteAgentOperationKind::GetTimelineDisplaySettings
        );
        assert_eq!(settings_json["type"], "get_timeline_display_settings");
        assert!(!format!("{settings:?}").contains("timeline-settings-token"));

        let draft_json = serde_json::to_value(&composer_draft).unwrap();
        assert_eq!(
            composer_draft.operation_kind(),
            RemoteAgentOperationKind::GetComposerDraft
        );
        assert_eq!(draft_json["type"], "get_composer_draft");
        assert!(!format!("{composer_draft:?}").contains("timeline-settings-token"));
    }

    #[test]
    fn remote_workbench_browse_directories_uses_a_stable_tag_and_operation_kind() {
        let request =
            RemoteWorkbenchRequest::BrowseDirectories(RemoteWorkbenchBrowseDirectoriesRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "browse-token".to_string(),
                },
                path: Some("/data/repos".to_string()),
            });

        assert_eq!(
            request.operation_kind(),
            RemoteWorkbenchOperationKind::BrowseDirectories
        );
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["type"], "browse_directories");
        assert_eq!(value["data"]["path"], "/data/repos");
        let decoded: RemoteWorkbenchRequest = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, request);
        assert!(!format!("{request:?}").contains("browse-token"));

        // A browse without a requested path lists the authority's first root.
        let defaulted =
            RemoteWorkbenchRequest::BrowseDirectories(RemoteWorkbenchBrowseDirectoriesRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "browse-token".to_string(),
                },
                path: None,
            });
        let value = serde_json::to_value(&defaulted).unwrap();
        assert_eq!(value["data"]["path"], serde_json::Value::Null);
    }

    #[test]
    fn remote_workbench_directory_listing_round_trips() {
        let listing = RemoteWorkspaceDirectoryListing {
            roots: vec!["/data".to_string()],
            path: "/data/repos".to_string(),
            parent: Some("/data".to_string()),
            entries: vec![RemoteWorkspaceDirectoryEntry {
                name: "vibex".to_string(),
                path: "/data/repos/vibex".to_string(),
            }],
        };
        let value = serde_json::to_value(&listing).unwrap();
        assert_eq!(value["roots"][0], "/data");
        assert_eq!(value["parent"], "/data");
        assert_eq!(value["entries"][0]["name"], "vibex");
        let decoded: RemoteWorkspaceDirectoryListing = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, listing);
    }

    #[test]
    fn remote_authentication_operation_query_uses_canonical_contract() {
        let operation_id = crate::AgentAuthenticationOperationId::new();
        let request = RemoteAgentRequest::GetAuthenticationOperation(
            RemoteAgentAuthenticationOperationRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "authentication-operation-token".to_string(),
                },
                operation_id: operation_id.clone(),
            },
        );

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteAgentOperationKind::GetAuthenticationOperation
        );
        assert_eq!(json["type"], "get_authentication_operation");
        assert_eq!(
            json["data"]["operationId"],
            serde_json::Value::String(operation_id.as_str().to_string())
        );
        assert!(!format!("{request:?}").contains("authentication-operation-token"));
    }

    #[test]
    fn opaque_deep_link_request_keeps_locator_inside_the_authenticated_agent_rpc() {
        let session_id = VibexSessionId::new();
        let request = RemoteAgentRequest::ResolveOpaqueLocator(RemoteAgentDeepLinkResolveRequest {
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "auth-token-returned-once".to_string(),
            },
            notification_id: "notification-a".to_string(),
            opaque_locator: session_id.as_str().to_string(),
        });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteAgentOperationKind::ResolveOpaqueLocator
        );
        assert_eq!(json["type"], "resolve_opaque_locator");
        assert_eq!(json["data"]["opaqueLocator"], session_id.as_str());
        assert!(!format!("{request:?}").contains("auth-token-returned-once"));
    }

    #[test]
    fn remote_agent_runtime_and_submission_queries_use_canonical_contracts() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "auth-token-returned-once".to_string(),
        };
        let session_id = VibexSessionId::new();
        let runtime = RemoteAgentRequest::GetRuntimeSelection(RemoteAgentRuntimeSelectionRequest {
            auth: auth.clone(),
            session_id: session_id.clone(),
        });
        let submission =
            RemoteAgentRequest::GetMessageSubmission(RemoteAgentMessageSubmissionRequest {
                auth,
                request: GetMessageSubmissionRequest {
                    session_id,
                    message_idempotency_key: "message-1".to_string(),
                },
            });

        assert_eq!(
            runtime.operation_kind(),
            RemoteAgentOperationKind::GetRuntimeSelection
        );
        assert_eq!(
            submission.operation_kind(),
            RemoteAgentOperationKind::GetMessageSubmission
        );
        assert_eq!(
            serde_json::to_value(runtime).unwrap()["type"],
            "get_runtime_selection"
        );
        let submission_json = serde_json::to_value(submission).unwrap();
        assert_eq!(submission_json["type"], "get_message_submission");
        assert_eq!(
            submission_json["data"]["request"]["messageIdempotencyKey"],
            "message-1"
        );
    }

    #[test]
    fn remote_agent_seamless_runtime_requests_use_canonical_contracts() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "auth-token-returned-once".to_string(),
        };
        let session_id = VibexSessionId::new();
        let desired = SessionRuntimeSelection {
            reasoning_effort: Some("high".to_string()),
            mode_id: Some("plan".to_string()),
            ..SessionRuntimeSelection::provider(
                AgentId::parse("codex").unwrap(),
                ProviderProfileId::new(),
                "model-a",
            )
        };
        let catalog = RemoteAgentRequest::ListRuntimeOptions(RemoteAgentRuntimeOptionsRequest {
            auth: auth.clone(),
            supports_agent_account_auth: true,
        });
        let set_desired =
            RemoteAgentRequest::SetDesiredRuntime(RemoteAgentSetDesiredRuntimeRequest {
                auth: auth.clone(),
                request: SetDesiredAgentSessionRuntimeRequest {
                    session_id: session_id.clone(),
                    idempotency_key: "runtime-selection-1".to_string(),
                    expected_revision: 7,
                    expected_selection_revision: 3,
                    desired,
                    interaction: RuntimeSelectionInteraction::Seamless,
                },
            });
        let switch_id = RuntimeSwitchId::new();
        let cancel =
            RemoteAgentRequest::CancelRuntimeSwitch(RemoteAgentCancelRuntimeSwitchRequest {
                auth,
                request: CancelAgentSessionRuntimeSwitchRequest {
                    session_id,
                    switch_id: switch_id.clone(),
                },
            });

        assert_eq!(
            catalog.operation_kind(),
            RemoteAgentOperationKind::ListRuntimeOptions
        );
        assert_eq!(
            set_desired.operation_kind(),
            RemoteAgentOperationKind::SetDesiredRuntime
        );
        assert_eq!(
            cancel.operation_kind(),
            RemoteAgentOperationKind::CancelRuntimeSwitch
        );
        assert_eq!(
            serde_json::to_value(catalog).unwrap()["type"],
            "list_runtime_options"
        );
        let set_desired_json = serde_json::to_value(set_desired).unwrap();
        assert_eq!(set_desired_json["type"], "set_desired_runtime");
        assert_eq!(
            set_desired_json["data"]["request"]["expectedSelectionRevision"],
            3
        );
        assert_eq!(
            set_desired_json["data"]["request"]["desired"]["modelId"],
            "model-a"
        );
        let cancel_json = serde_json::to_value(cancel).unwrap();
        assert_eq!(cancel_json["type"], "cancel_runtime_switch");
        assert_eq!(
            cancel_json["data"]["request"]["switchId"],
            switch_id.as_str()
        );
    }

    #[test]
    fn remote_workbench_request_serializes_with_stable_tag_and_auth_boundary() {
        let workspace_id =
            crate::ids::WorkspaceId::parse("workspace_00000000000000000000000000000000").unwrap();
        let request = RemoteWorkbenchRequest::FileRead(RemoteFileReadRequest {
            auth: RemoteAuthProof {
                device_id: DeviceId::new(),
                auth_token: "auth-token-returned-once".to_string(),
            },
            request: FileReadRequest {
                workspace_id,
                path: "src/lib.rs".to_string(),
                max_bytes: Some(4096),
                encoding_override: None,
            },
        });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteWorkbenchOperationKind::FileRead
        );
        assert_eq!(json["type"], "file_read");
        assert_eq!(json["data"]["request"]["path"], "src/lib.rs");
        assert_eq!(
            json["data"]["auth"]["authToken"],
            "auth-token-returned-once"
        );
    }

    #[test]
    fn remote_workbench_delete_workspace_serializes_with_stable_tag() {
        let workspace_id = crate::ids::WorkspaceId::new();
        let request =
            RemoteWorkbenchRequest::DeleteWorkspace(RemoteWorkbenchDeleteWorkspaceRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "workspace-delete-token".to_string(),
                },
                workspace_id: workspace_id.clone(),
            });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteWorkbenchOperationKind::DeleteWorkspace
        );
        assert_eq!(json["type"], "delete_workspace");
        assert_eq!(json["data"]["workspaceId"], workspace_id.as_str());
    }

    #[test]
    fn remote_worktree_reads_have_distinct_stable_operation_tags() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "auth-token-returned-once".to_string(),
        };
        let workspace_id = crate::ids::WorkspaceId::new();
        let eligibility =
            RemoteWorkbenchRequest::GitWorktreeEligibility(RemoteGitWorktreeEligibilityRequest {
                auth: auth.clone(),
                workspace_id: workspace_id.clone(),
            });
        let snapshot =
            RemoteWorkbenchRequest::GitWorktreeSnapshot(RemoteGitWorktreeSnapshotRequest {
                auth,
                workspace_id,
            });

        assert_eq!(
            eligibility.operation_kind(),
            RemoteWorkbenchOperationKind::GitWorktreeEligibility
        );
        assert_eq!(
            snapshot.operation_kind(),
            RemoteWorkbenchOperationKind::GitWorktreeSnapshot
        );
        assert_eq!(
            serde_json::to_value(&eligibility).unwrap()["type"],
            "git_worktree_eligibility"
        );
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap()["type"],
            "git_worktree_snapshot"
        );
        assert!(!format!("{eligibility:?}{snapshot:?}").contains("auth-token-returned-once"));
    }

    /// A draft fetch is a read-class Provider action, and the key it carries for
    /// its one call never reaches Debug output on either side of the envelope.
    #[test]
    fn remote_draft_fetch_keeps_the_typed_key_out_of_debug() {
        let request = RemoteProviderRequest::FetchAgentModelProviderDraftModels(
            RemoteAgentModelProviderDraftFetchModelsRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "auth-token-returned-once".to_string(),
                },
                request: crate::AgentModelProviderDraftFetchModelsRequest {
                    agent_id: AgentId::parse("codex").unwrap(),
                    base_url: "https://gateway.example.test".to_string(),
                    api_key: "sk-draft-secret".to_string(),
                    configured_models: Vec::new(),
                    provider_options: None,
                },
            },
        );

        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            request.operation_kind(),
            RemoteProviderOperationKind::FetchAgentModelProviderDraftModels
        );
        assert_eq!(json["type"], "fetch_agent_model_provider_draft_models");
        assert_eq!(json["data"]["request"]["apiKey"], "sk-draft-secret");

        let debug = format!("{request:?}");
        assert!(!debug.contains("sk-draft-secret"));
        assert!(!debug.contains("auth-token-returned-once"));
    }

    #[test]
    fn remote_provider_request_serializes_with_stable_tag_and_auth_boundary() {
        let request =
            RemoteProviderRequest::RunHealthProbes(RemoteProviderRunHealthProbesRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "auth-token-returned-once".to_string(),
                },
                request: ProviderRunHealthProbesRequest {
                    provider_profile_ids: None,
                    probe_kinds: None,
                },
            });

        let json = serde_json::to_value(&request).unwrap();

        assert_eq!(
            request.operation_kind(),
            RemoteProviderOperationKind::RunHealthProbes
        );
        assert_eq!(json["type"], "run_health_probes");
        assert_eq!(
            json["data"]["auth"]["authToken"],
            "auth-token-returned-once"
        );
        assert!(json["data"]["request"]["providerProfileIds"].is_null());
    }

    #[test]
    fn remote_agent_config_summary_excludes_private_agent_fields() {
        let request =
            RemoteProviderRequest::ListAgentSummaries(RemoteAgentConfigSummaryListRequest {
                auth: RemoteAuthProof {
                    device_id: DeviceId::new(),
                    auth_token: "agent-summary-auth-token".to_string(),
                },
                include_disabled: true,
            });
        assert_eq!(
            request.operation_kind(),
            RemoteProviderOperationKind::ListAgentSummaries
        );
        assert_eq!(
            serde_json::to_value(&request).unwrap()["type"],
            "list_agent_summaries"
        );

        let response = RemoteAgentConfigSummaryListResponse {
            agents: vec![RemoteAgentConfigSummary {
                id: AgentId::parse("codex").unwrap(),
                label: "Codex".to_string(),
                enabled: true,
                installed: true,
                configured: true,
                config_status: AgentConfigStatus::Configured,
                runtime_status: AgentRuntimeStatus::Ready,
                model_count: 3,
                updated_at_ms: Some(7),
            }],
        };
        let json = serde_json::to_value(response).unwrap();
        let agent = &json["agents"][0];
        for private_field in [
            "command",
            "env",
            "params",
            "nativeConfigPaths",
            "diagnostics",
        ] {
            assert!(agent.get(private_field).is_none());
        }
    }

    #[test]
    fn remote_runtime_probe_requests_use_stable_tags_and_canonical_contracts() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "runtime-probe-auth-token".to_string(),
        };
        let probe_id = AgentRuntimeProbeId::new();
        let requests = [
            (
                RemoteProviderRequest::StartRuntimeProbe(RemoteAgentRuntimeProbeStartRequest {
                    auth: auth.clone(),
                    request: AgentRuntimeProbeStartRequest {
                        runtime_profile_id: crate::AgentRuntimeProfileId::new(),
                        binding_id: None,
                        workspace_key: "remote-probe-workspace".to_string(),
                        timeout_ms: crate::MIN_PROBE_TIMEOUT_MS,
                        minimal_prompt: false,
                    },
                }),
                RemoteProviderOperationKind::StartRuntimeProbe,
                "start_runtime_probe",
            ),
            (
                RemoteProviderRequest::GetRuntimeProbe(RemoteAgentRuntimeProbeGetRequest {
                    auth: auth.clone(),
                    probe_id: probe_id.clone(),
                }),
                RemoteProviderOperationKind::GetRuntimeProbe,
                "get_runtime_probe",
            ),
            (
                RemoteProviderRequest::ListRuntimeProbes(RemoteAgentRuntimeProbeListRequest {
                    auth: auth.clone(),
                    request: AgentRuntimeProbeListRequest::default(),
                }),
                RemoteProviderOperationKind::ListRuntimeProbes,
                "list_runtime_probes",
            ),
            (
                RemoteProviderRequest::CancelRuntimeProbe(RemoteAgentRuntimeProbeCancelRequest {
                    auth,
                    request: AgentRuntimeProbeCancelRequest {
                        probe_id,
                        expected_revision: 7,
                    },
                }),
                RemoteProviderOperationKind::CancelRuntimeProbe,
                "cancel_runtime_probe",
            ),
        ];

        for (request, operation, tag) in requests {
            assert_eq!(request.operation_kind(), operation);
            let value = serde_json::to_value(&request).unwrap();
            assert_eq!(value["type"], tag);
            let decoded: RemoteProviderRequest = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, request);
            assert!(!format!("{request:?}").contains("runtime-probe-auth-token"));
        }
    }

    #[test]
    fn remote_agent_subscription_quota_requests_round_trip() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "subscription-quota-auth-token".to_string(),
        };
        let requests = [
            (
                RemoteAgentRequest::GetSubscriptionQuota(RemoteAgentSubscriptionQuotaRequest {
                    auth: auth.clone(),
                    agent_id: AgentId::parse("codex").unwrap(),
                    force_refresh: true,
                }),
                RemoteAgentOperationKind::GetSubscriptionQuota,
                "get_subscription_quota",
            ),
            (
                RemoteAgentRequest::ListSubscriptionQuotas(
                    RemoteAgentSubscriptionQuotaListRequest {
                        auth,
                        force_refresh: false,
                    },
                ),
                RemoteAgentOperationKind::ListSubscriptionQuotas,
                "list_subscription_quotas",
            ),
        ];

        for (request, operation, tag) in requests {
            assert_eq!(request.operation_kind(), operation);
            let value = serde_json::to_value(&request).unwrap();
            assert_eq!(value["type"], tag);
            let decoded: RemoteAgentRequest = serde_json::from_value(value).unwrap();
            assert_eq!(decoded, request);
            assert!(!format!("{request:?}").contains("subscription-quota-auth-token"));
        }
    }

    #[test]
    fn remote_parity_requests_preserve_breach_safety_and_redaction() {
        let auth = RemoteAuthProof {
            device_id: DeviceId::new(),
            auth_token: "parity-auth-token-secret".to_string(),
        };

        let sensitive_provider_requests = [
            (
                RemoteProviderRequest::SetImChannelBotToken(RemoteImChannelBotTokenRequest {
                    auth: auth.clone(),
                    request: crate::ImChannelSecretUpdateRequest {
                        channel_id: crate::ImChannelId::new(),
                        bot_token: "tg-bot-token-super-secret".to_string(),
                    },
                }),
                true,
            ),
            (
                RemoteProviderRequest::SetImChannelAppSecret(RemoteImChannelAppSecretRequest {
                    auth: auth.clone(),
                    request: crate::ImChannelAppSecretUpdateRequest {
                        channel_id: crate::ImChannelId::new(),
                        app_secret: "feishu-app-secret-value".to_string(),
                    },
                }),
                true,
            ),
            (
                RemoteProviderRequest::CreateImPairingCode(RemoteImPairingCodeCreateRequest {
                    auth: auth.clone(),
                    request: crate::ImPairingRequest {
                        channel_id: crate::ImChannelId::new(),
                        ttl_ms: Some(60_000),
                        scope: crate::ImPairingScope::default(),
                        target_chat_id: None,
                    },
                }),
                true,
            ),
            (
                RemoteProviderRequest::CreateComputeWorkerPairingCode(
                    RemoteComputeWorkerPairingCodeRequest {
                        auth: auth.clone(),
                        ttl_ms: Some(60_000),
                    },
                ),
                true,
            ),
            (
                RemoteProviderRequest::HelperComplete(RemoteHelperCompleteRequest {
                    auth: auth.clone(),
                    request: crate::HelperCompletionRequest {
                        target: crate::HelperTarget::Gateway {
                            model: "gpt-4o-mini".to_string(),
                        },
                        system: String::new(),
                        user: "prompt".to_string(),
                        temperature: None,
                        max_tokens: 64,
                        timeout: std::time::Duration::from_secs(30),
                    },
                }),
                false,
            ),
            (
                RemoteProviderRequest::TestModelProviderProxy(
                    RemoteModelProviderProxyTestRequest {
                        auth: auth.clone(),
                        request: crate::ModelProviderProxyTestRequest {
                            model_provider_profile_id: crate::ModelProviderProfileId::new(),
                            credential_id: RequestId::new(),
                        },
                    },
                ),
                false,
            ),
        ];

        for (req, expected_mutation) in sensitive_provider_requests {
            assert!(
                !req.is_read_only(),
                "sensitive provider request {:?} must not be classified as read-only (BREACH safety)",
                req.operation_kind()
            );
            assert_eq!(
                req.is_mutation(),
                expected_mutation,
                "unexpected is_mutation() for {:?}",
                req.operation_kind()
            );
            let debug_repr = format!("{req:?}");
            assert!(!debug_repr.contains("parity-auth-token-secret"));
            assert!(!debug_repr.contains("tg-bot-token-super-secret"));
            assert!(!debug_repr.contains("feishu-app-secret-value"));
        }

        let wb_mut = RemoteWorkbenchRequest::FileWriteBytes(RemoteFileWriteBytesRequest {
            auth: auth.clone(),
            request: crate::FileWriteBytesRequest {
                workspace_id: crate::WorkspaceId::new(),
                path: "img.png".to_string(),
                bytes_base64: "c2VjcmV0X2J5dGVz".to_string(),
                offset: 0,
                truncate: true,
                create_if_missing: true,
                overwrite: true,
            },
        });
        assert!(!wb_mut.is_read_only());
        assert!(!format!("{wb_mut:?}").contains("c2VjcmV0X2J5dGVz"));

        let bot_id = crate::BotId::new();
        assert!(
            crate::RemoteBotAction::ListBotWorkspaceFiles {
                bot_id: bot_id.clone(),
                relative_dir: None,
            }
            .is_read_only()
        );
        assert!(
            crate::RemoteBotAction::ReadBotWorkspaceFile {
                bot_id: bot_id.clone(),
                relative_path: "notes.md".to_string(),
                max_bytes: None,
            }
            .is_read_only()
        );
        assert!(
            crate::RemoteBotAction::ReadBotDoc {
                bot_id: bot_id.clone(),
                target: crate::BotDocKind::GlobalMemory,
            }
            .is_read_only()
        );
        assert!(
            !crate::RemoteBotAction::WriteBotDoc {
                bot_id: bot_id.clone(),
                target: crate::BotDocKind::GlobalMemory,
                content: "hello".to_string(),
            }
            .is_read_only()
        );
        assert!(
            !crate::RemoteBotAction::RunBotRoutineNow {
                bot_id,
                task_id: crate::ScheduledTaskId::new(),
            }
            .is_read_only()
        );

        // Wave 4: Storage, Network Proxy (BREACH-safe + redacted), Managed Agent Updates,
        // and Plugin archive/OAuth redaction.
        let proxy_cfg = crate::RuntimeNetworkProxyConfig {
            mode: crate::RuntimeNetworkProxyMode::Custom,
            proxy_url: Some("http://alice:proxy-pass-secret@proxy.internal:8080".to_string()),
            bypass: "localhost".to_string(),
        };
        let wave4_sensitive_requests = [
            (
                RemoteProviderRequest::ClearStorage(RemoteStorageClearRequest {
                    auth: auth.clone(),
                    kind: crate::StorageCleanupKind::Diagnostics,
                }),
                true,
            ),
            (
                RemoteProviderRequest::GetNetworkProxy(RemoteNetworkProxyGetRequest {
                    auth: auth.clone(),
                }),
                false,
            ),
            (
                RemoteProviderRequest::SetNetworkProxy(RemoteNetworkProxySetRequest {
                    auth: auth.clone(),
                    config: proxy_cfg.clone(),
                }),
                true,
            ),
            (
                RemoteProviderRequest::TestNetworkProxy(RemoteNetworkProxyTestRequest {
                    auth: auth.clone(),
                    config: proxy_cfg,
                }),
                false,
            ),
            (
                RemoteProviderRequest::CheckAllAgentUpdates(RemoteAgentUpdateCheckAllRequest {
                    auth: auth.clone(),
                    reason: crate::AgentUpdateCheckReason::ManualAll,
                }),
                false,
            ),
            (
                RemoteProviderRequest::UpdateAllAgents(RemoteAgentUpdateAllRequest {
                    auth: auth.clone(),
                }),
                true,
            ),
            (
                RemoteProviderRequest::SetAgentUpdateSettings(
                    RemoteAgentUpdateSettingsSetRequest {
                        auth: auth.clone(),
                        settings: crate::AgentUpdateSettings::default(),
                    },
                ),
                true,
            ),
        ];
        for (req, expected_mutation) in wave4_sensitive_requests {
            assert!(
                !req.is_read_only(),
                "wave 4 request {:?} must not be read-only (BREACH safety)",
                req.operation_kind()
            );
            assert_eq!(req.is_mutation(), expected_mutation);
            let debug_repr = format!("{req:?}");
            assert!(!debug_repr.contains("parity-auth-token-secret"));
            assert!(!debug_repr.contains("proxy-pass-secret"));
        }
        assert!(
            RemoteProviderRequest::GetStorageUsage(RemoteStorageUsageRequest {
                auth: auth.clone(),
            })
            .is_read_only()
        );
        assert!(
            RemoteProviderRequest::GetAgentUpdateSnapshot(RemoteAgentUpdateSnapshotRequest {
                auth: auth.clone(),
            })
            .is_read_only()
        );
        assert!(
            RemoteProviderRequest::GetAgentUpdateSettings(RemoteAgentUpdateSettingsGetRequest {
                auth,
            })
            .is_read_only()
        );

        let upload_req = crate::PluginInstallArchiveBytesRequest {
            file_name: "demo.vbxpkg".to_string(),
            archive_base64: "c2VjcmV0X2FyY2hpdmVfYnl0ZXM=".to_string(),
            approved_permissions: Vec::new(),
        };
        assert!(!format!("{upload_req:?}").contains("c2VjcmV0X2FyY2hpdmVfYnl0ZXM="));

        let oauth_exchange = crate::PluginOAuthCodeExchangeRequest {
            plugin_id: crate::PluginId::parse("local.demo").unwrap(),
            code: "oauth-code-secret-value".to_string(),
            redirect_uri: "http://127.0.0.1:43210/oauth/callback".to_string(),
            pkce_verifier: Some("pkce-verifier-secret-value".to_string()),
        };
        let oauth_dbg = format!("{oauth_exchange:?}");
        assert!(!oauth_dbg.contains("oauth-code-secret-value"));
        assert!(!oauth_dbg.contains("pkce-verifier-secret-value"));
    }
}
