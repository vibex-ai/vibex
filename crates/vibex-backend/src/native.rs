use std::sync::Arc;
use std::time::Duration;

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
    AgentModelProviderDisplayOrderListRequest, AgentModelProviderDisplayOrderListResponse,
    AgentModelProviderDisplayOrderSetRequest, AgentModelProviderDisplayOrderSetResponse,
    AgentModelProviderDraftFetchModelsRequest, AgentModelProviderDraftFetchModelsResponse,
    AgentModelProviderProfileCreateRequest, AgentModelProviderProfileDeleteRequest,
    AgentModelProviderProfileFetchModelsRequest, AgentModelProviderProfileFetchModelsResponse,
    AgentModelProviderProfileSecretValueRequest, AgentModelProviderProfileSecretValueResponse,
    AgentModelProviderProfileSecretValueUpdateRequest, AgentModelProviderProfileTestRequest,
    AgentModelProviderProfileTestResult, AgentModelProviderProfileUpdateRequest,
    AgentRefreshSnapshotRequest, AgentRefreshSnapshotResponse, AgentRuntimeOptionProbeRequest,
    AgentRuntimeOptionProbeResult, AgentSession, AgentSessionRuntimeSelectionState,
    AgentSnapshotEntry, AgentUpdateConfigRequest, AgentUsageStatistics,
    AgentUsageStatisticsRequest, AutomationGraph, AutomationGraphCreateRequest,
    AutomationGraphDefinitionUpdateRequest, AutomationGraphId, AutomationGraphListRequest,
    AutomationGraphStatus, AutomationGraphUpdateRequest, AutomationRun, AutomationRunCancelRequest,
    AutomationRunListRequest, AutomationRunResumeRequest, AutomationRunStartRequest,
    AutomationRunStep, AutomationRunStepListRequest, BackupCreateOutcome, BackupCreatePayload,
    BackupInspectOutcome, BackupInspectPayload, BackupRestoreOutcome, BackupRestorePayload,
    BrowserActionRecord, BrowserAvailability, BrowserCaptureQuality, BrowserSession,
    BrowserSessionId, BrowserSessionSnapshot, BrowserTab, BrowserTabId,
    CancelAgentSessionRuntimeSwitchRequest, ContinueAgentTurnRequest, CreateAgentSessionRequest,
    DiagnosticExportOutcome, DiagnosticExportPayload, DismissUiSurfaceRequest,
    FetchTimelineRequest, FileHexSliceRequest, FileHexSliceResponse, FileLinesWindowRequest,
    FileLinesWindowResponse, FileMutationRequest, FileReadRequest, FileReadResponse,
    FileSearchRequest, FileSearchResult, FileTreeEntry, FileTreeRequest, FileWriteRequest,
    ForkAgentSessionRequest, GatewayAgentUpdateRequest, GatewayCapabilityField,
    GatewayCapabilitySuggestion, GatewayRequestSummary, GatewaySettingsUpdateRequest,
    GatewaySnapshot, GetMessageSubmissionRequest, GitBranchListResponse, GitCommitDetail,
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
    GitWorktreeRestoreRequest, Hook, HookCreateRequest, HookDeleteRequest, HookInstallPreview,
    HookInstallPreviewRequest, HookUpdateRequest, ImBindingId, ImBindingSummary, ImChannelDraft,
    ImChannelId, ImChannelSummary, ImChannelTestReport, ImPairingCodeInfo, ImPairingRequest,
    ImPrincipalId, ImPrincipalSummary, ManagementSnapshotPayload, MarketIcon, McpAppBridgeRequest,
    McpAppBridgeResponse, McpMarketIcon, McpMarketInstallRequest, McpMarketInstallResult,
    McpMarketSearchRequest, McpMarketSearchResponse, McpServer, McpServerAgentMatrix,
    McpServerAgentMatrixListRequest, McpServerCreateRequest, McpServerDeleteRequest,
    McpServerDiscoverRequest, McpServerDiscoveryResponse, McpServerImportRequest,
    McpServerImportResult, McpServerSetAgentMatrixRequest, McpServerUpdateRequest,
    McpServerValidateRequest, McpServerValidationResult, MessageSubmissionState,
    ModelCapabilitySuggestionRequest, OpenWorkspaceRequest, ProjectId, ProjectRecord, Prompt,
    PromptCreateRequest, PromptDeleteRequest, PromptUpdateRequest, PromptUsage,
    PromptUsageRecordRequest, PromptValidateRequest, PromptValidationResult,
    ProviderCapabilitySummary, ProviderConfiguredModel, ProviderHealthSummary,
    ProviderNativeExportApplyRequest, ProviderNativeExportApplyResult,
    ProviderNativeExportListRequest, ProviderNativeExportPreview,
    ProviderNativeExportPreviewRequest, ProviderNativeExportRecordSummary,
    ProviderNativeExportRollbackRequest, ProviderNativeExportRollbackResult,
    ProviderNativeImportCreateRequest, ProviderNativeImportCreateResult,
    ProviderNativeImportPreview, ProviderNativeImportPreviewRequest, ProviderProfile,
    ProviderProfileId, ProviderRunCapabilityProbesRequest, ProviderRunCapabilityProbesResult,
    ProviderRunHealthProbesRequest, ProviderRunHealthProbesResult, ProviderUsageListRequest,
    ProviderUsageSummary, RcImportOutcome, RcImportPayload, ReadUiSurfaceHtmlRequest,
    ReadUiSurfaceHtmlResponse, ReadUiSurfaceSnapshotRequest, ReadUiSurfaceSnapshotResponse,
    RemoteAuditListRequest, RemoteAuditRecord, RemoteCreatePairingCodeRequest,
    RemoteCreatePairingCodeResponse, RemoteCreatePairingOfferRequest,
    RemoteCreatePairingOfferResponse, RemoteDeviceDetail, RemoteProviderManagementSnapshot,
    RemoteRenameDeviceRequest, RemoteRevokeDeviceRequest, RemoteSidebarOrganizationMutation,
    RemoteSidebarOrganizationSnapshot, RenameAgentSessionRequest, RenameProjectRequest,
    ReplaceUserMessagePayload, ResolveElicitationRequest, ResolvePermissionRequest,
    ScheduledTaskAttentionListRequest, ScheduledTaskAttentionSummary,
    ScheduledTaskAuditListRequest, ScheduledTaskAuditRecord, ScheduledTaskCreateRequest,
    ScheduledTaskId, ScheduledTaskListRequest, ScheduledTaskRun, ScheduledTaskRunListRequest,
    ScheduledTaskUpdateRequest, SendAgentMessageRequest, SessionRuntimeOptionCatalog,
    SetDesiredAgentSessionRuntimeRequest, SetUiSurfacePinnedRequest, Skill, SkillAgentMatrix,
    SkillAgentMatrixListRequest, SkillCreateRequest, SkillDeleteRequest, SkillDiscoverRequest,
    SkillDiscoveryResponse, SkillImportRequest, SkillImportResult, SkillMarketDocument,
    SkillMarketDocumentRequest, SkillMarketInstallRequest, SkillMarketInstallResult,
    SkillMarketSearchRequest, SkillMarketSearchResponse, SkillMarketSummaryRequest,
    SkillMarketSummaryResponse, SkillSetAgentMatrixRequest, SkillUpdateRequest,
    SkillValidateRequest, SkillValidationResult, SteerAgentMessageRequest, SteerAgentMessageResult,
    SubmitUiSurfaceRequest, TerminalCreateRequest, TerminalId, TerminalResizeRequest,
    TerminalSession, TerminalSnapshot, TerminalStatus, TerminalWriteRequest, TimelineItem,
    TimelinePage, VibexSessionId, WorkspaceId,
};
use vibex_desktop_runtime::{
    AuthoritativeRefetch, DesktopEvent, DesktopEventReceiver, DesktopEventStream, DesktopRuntime,
    DesktopRuntimeFacade, RelayClientConnectionState, TerminalHandle, WorktreeCreateContext,
};

use crate::{
    AgentBackend, AgentModelOwnedCatalogRequest, BackendCapabilitySnapshot, BackendError,
    BackendEvent, BackendEventStream, BackendEventSubscription, BackendFacade, BackendFuture,
    BackendOperation, BackendProjection, BackendRefetch, BackendResult, BrowserBackend,
    BrowserDialogResolution, BrowserFrameBatch, BrowserFrameSubscription, BrowserInputRequest,
    BrowserSessionOpenRequest, BrowserTabOpenRequest, BrowserTabSelection, BrowserViewportRequest,
    DeviceBackend, FileBackend, GitBackend, ImChannelAppSecretUpdateRequest,
    ImChannelDefaultSessionUpdate, ImChannelEnabledRequest, ImChannelEventFilterUpdate,
    ImChannelLocaleUpdate, ImChannelSecretUpdateRequest, ManagementBackend,
    ManagementProfileSelectionRequest, MutationRequest, RelayConnectionState, RelayStatusSummary,
    SidebarBackend, TerminalBackend, TerminalFrame, TerminalFrameBatch, TerminalFrameSubscription,
    WorkspaceBackend, WorkspaceSummary,
};
use vibex_desktop_model::{SidebarMutationOutcome, SidebarOrganizationView, UiStateStore};

#[derive(Clone)]
pub struct NativeBackend {
    runtime: Arc<DesktopRuntime>,
}

impl NativeBackend {
    pub fn new(runtime: Arc<DesktopRuntime>) -> Self {
        Self { runtime }
    }

    pub fn runtime(&self) -> &Arc<DesktopRuntime> {
        &self.runtime
    }

    pub fn capability_snapshot(&self) -> BackendCapabilitySnapshot {
        let mut snapshot = BackendCapabilitySnapshot::desktop_native_v1();
        if !self
            .runtime
            .management()
            .remote()
            .gateway()
            .pairing_routes_available()
        {
            // Both pairing shapes are offers underneath: without a route to
            // offer, neither a scanned QR nor a discovered window could be
            // claimed, so the runtime stops claiming it can pair at all.
            snapshot
                .device
                .operations
                .remove(&BackendOperation::DevicePairing);
            snapshot
                .device
                .operations
                .remove(&BackendOperation::DeviceLanPairing);
        }
        snapshot
    }

    pub fn facade(self: &Arc<Self>) -> BackendFacade {
        BackendFacade::new(
            self.capability_snapshot(),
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

async fn run_provider_blocking<T, F>(runtime: &DesktopRuntime, operation: F) -> BackendResult<T>
where
    T: Send + 'static,
    F: FnOnce(vibex_desktop_runtime::ProviderManagementFacade) -> vibex_core::VibexResult<T>
        + Send
        + 'static,
{
    let service = runtime.management().providers().management();
    // Provider probes and model fetches construct `reqwest::blocking::Client`.
    // Dropping that client inline on a Tokio async worker thread panics with
    // "Cannot drop a runtime in a context where blocking is not allowed".
    tokio::task::spawn_blocking(move || operation(service))
        .await
        .map_err(|error| {
            BackendError::failed(
                "provider_probe_task_failed",
                format!("the provider probe task did not complete: {error}"),
            )
        })?
        .map_err(Into::into)
}

struct NativeEventSubscription {
    receiver: DesktopEventReceiver,
}

impl BackendEventSubscription for NativeEventSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<BackendEvent>> {
        Box::pin(async move {
            match self.receiver.recv().await {
                Ok(event) => Ok(Some(map_desktop_event(event))),
                Err(_) => Ok(None),
            }
        })
    }
}

fn map_desktop_event(event: DesktopEvent) -> BackendEvent {
    match event {
        DesktopEvent::Timeline(event) => BackendEvent::Timeline(event),
        DesktopEvent::SessionUpdated(session) => BackendEvent::SessionUpdated(session),
        DesktopEvent::SessionsRemoved(session_ids) => BackendEvent::SessionsRemoved(session_ids),
        DesktopEvent::SessionInterrupted(session_id) => {
            BackendEvent::SessionInterrupted(session_id)
        }
        DesktopEvent::MessageSubmission(event) => BackendEvent::MessageSubmission(event),
        DesktopEvent::Runtime(event) => BackendEvent::Runtime(event),
        DesktopEvent::RuntimeSelection(event) => BackendEvent::RuntimeSelection(event),
        DesktopEvent::ProviderConfigChanged(_) => {
            BackendEvent::ProjectionInvalidated(BackendProjection::Management)
        }
        DesktopEvent::PluginsChanged(event) => BackendEvent::PluginsChanged(event),
        DesktopEvent::ModelGateway(event) => BackendEvent::ModelGateway(event),
        DesktopEvent::AgentQuotaUpdated(quota) => BackendEvent::AgentQuotaUpdated(quota),
        DesktopEvent::AgentQuotaLimitNotice(notice) => BackendEvent::AgentQuotaLimitNotice(notice),
        DesktopEvent::UsageInvalidated => {
            BackendEvent::ProjectionInvalidated(BackendProjection::Usage)
        }
        DesktopEvent::Lagged {
            stream,
            skipped,
            refetch,
        } => BackendEvent::Lagged {
            stream: map_event_stream(stream),
            skipped,
            refetch: map_refetch(refetch),
            observed_live: false,
        },
        DesktopEvent::Shutdown => BackendEvent::Disconnected,
    }
}

fn map_event_stream(stream: DesktopEventStream) -> BackendEventStream {
    match stream {
        DesktopEventStream::Timeline => BackendEventStream::Timeline,
        DesktopEventStream::Runtime => BackendEventStream::Runtime,
        DesktopEventStream::RuntimeSelection => BackendEventStream::RuntimeSelection,
        DesktopEventStream::Usage => BackendEventStream::Usage,
        DesktopEventStream::Fanout => BackendEventStream::Fanout,
    }
}

fn map_refetch(refetch: AuthoritativeRefetch) -> BackendRefetch {
    BackendRefetch {
        session_id: refetch.session_id,
        timeline: refetch.timeline,
        runtime: refetch.runtime,
        runtime_selection: refetch.runtime_selection,
        projection: refetch.usage.then_some(BackendProjection::Usage),
    }
}

impl AgentBackend for NativeBackend {
    fn team_snapshot(
        &self,
        request: vibex_core::TeamSnapshotRequest,
    ) -> BackendFuture<'_, vibex_core::TeamSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .vibex_use()
                .human_team_snapshot(request)
                .await
                .map_err(Into::into)
        })
    }

    fn session_tree(
        &self,
        request: vibex_core::SessionTreeRequest,
    ) -> BackendFuture<'_, vibex_core::SessionTreePage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .vibex_use()
                .human_session_tree(request)
                .await
                .map_err(Into::into)
        })
    }

    fn send_message_with_mentions(
        &self,
        request: MutationRequest<vibex_core::HumanAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<vibex_core::TimelineItem>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .vibex_use()
                .human_send_message_with_mentions(request.payload, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn set_session_access(
        &self,
        request: MutationRequest<vibex_core::SessionAccessRequest>,
    ) -> BackendFuture<'_, vibex_core::SessionAccessResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let key = request
                .idempotency_key
                .clone()
                .unwrap_or_else(|| request.request_id.to_string());
            runtime
                .vibex_use()
                .human_set_session_access(request.payload, key, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn delegate_session(
        &self,
        request: MutationRequest<vibex_core::HumanDelegationRequest>,
    ) -> BackendFuture<'_, vibex_core::HumanDelegationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let key = request
                .idempotency_key
                .clone()
                .unwrap_or_else(|| request.request_id.to_string());
            runtime
                .vibex_use()
                .human_delegate_session(request.payload, key, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn control_team_task(
        &self,
        request: MutationRequest<vibex_core::TeamTaskControlRequest>,
    ) -> BackendFuture<'_, vibex_core::DelegationTaskView> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let key = request
                .idempotency_key
                .clone()
                .unwrap_or_else(|| request.request_id.to_string());
            runtime
                .vibex_use()
                .human_control_team_task(request.payload, key, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn present_team(
        &self,
        request: MutationRequest<vibex_core::TeamPresentationRequest>,
    ) -> BackendFuture<'_, vibex_core::PresentationOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let key = request
                .idempotency_key
                .clone()
                .unwrap_or_else(|| request.request_id.to_string());
            runtime
                .vibex_use()
                .human_present_team(request.payload, key, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn acknowledge_team_events(
        &self,
        request: MutationRequest<vibex_core::TeamAcknowledgeRequest>,
    ) -> BackendFuture<'_, usize> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .vibex_use()
                .human_acknowledge_team_events(request.payload, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
        Ok(Box::new(NativeEventSubscription {
            receiver: self.runtime.subscribe(),
        }))
    }

    fn agent_tool_preferences(&self) -> BackendFuture<'_, vibex_core::AgentToolPreferences> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.agent().manager().agent_tool_preferences())
        })
    }

    fn set_agent_tool_enabled(
        &self,
        request: MutationRequest<vibex_core::AgentToolPreferenceUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentToolPreferences> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let manager = runtime.agent().manager();
            manager.set_agent_tool_enabled(
                request.payload.agent_id.as_str(),
                request.payload.tool,
                request.payload.enabled,
            );
            // The whole answer comes back rather than the one row that
            // changed: the panels are stored as the disabled sets, and a
            // client that patched its own copy would be guessing at the other
            // one's state.
            Ok(manager.agent_tool_preferences())
        })
    }

    fn list_sessions(&self, include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .list_root_sessions(include_archived)
                .await
                .map_err(Into::into)
        })
    }

    fn open_session(&self, session_id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .get_session(&session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn create_terminal_session(
        &self,
        request: MutationRequest<vibex_core::CreateTerminalSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .create_terminal_session(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn restart_terminal_session(
        &self,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .restart_terminal_session(&session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn create_session(
        &self,
        request: MutationRequest<CreateAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .create_session(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .fetch_timeline(request)
                .await
                .map_err(Into::into)
        })
    }

    fn fetch_timeline_item(
        &self,
        request: vibex_core::FetchTimelineItemRequest,
    ) -> BackendFuture<'_, TimelineItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .fetch_timeline_item(request)
                .await
                .map_err(|error| {
                    if error.code == "timeline_item_not_found" {
                        crate::BackendError::conflict(
                            "agent_timeline_item_missing",
                            "the Agent timeline item is no longer available",
                        )
                    } else {
                        error.into()
                    }
                })
        })
    }

    fn fetch_turn_index(
        &self,
        request: vibex_core::FetchTurnIndexRequest,
    ) -> BackendFuture<'_, vibex_core::TimelineTurnIndex> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .fetch_turn_index(request)
                .await
                .map_err(Into::into)
        })
    }

    fn get_timeline_display_settings(
        &self,
    ) -> BackendFuture<'_, vibex_core::AgentTimelineDisplaySettings> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.timeline_display_settings())
        })
    }

    fn set_timeline_display_settings(
        &self,
        request: MutationRequest<vibex_core::AgentTimelineDisplaySettings>,
    ) -> BackendFuture<'_, vibex_core::AgentTimelineDisplaySettings> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.set_timeline_display_settings(request.payload);
            Ok(runtime.timeline_display_settings())
        })
    }

    fn get_composer_draft(&self, session_id: VibexSessionId) -> BackendFuture<'_, Option<String>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.session_composer_draft(session_id.as_str()))
        })
    }

    fn set_composer_draft(
        &self,
        session_id: VibexSessionId,
        draft: Option<String>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.set_session_composer_draft(session_id.as_str(), draft);
            Ok(())
        })
    }

    fn scan_local_history(&self) -> BackendFuture<'_, vibex_core::LocalHistoryScanResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .scan_local_history()
                .await
                .map_err(Into::into)
        })
    }

    fn import_local_history(
        &self,
        request: MutationRequest<Vec<vibex_core::LocalHistorySelection>>,
    ) -> BackendFuture<'_, vibex_core::LocalHistoryImportResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .import_local_history(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn fork_session(
        &self,
        request: MutationRequest<ForkAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .fork_session(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn export_session_clone_bundle(
        &self,
        request: vibex_core::SessionCloneExportRequest,
    ) -> BackendFuture<'_, vibex_core::SessionCloneBundle> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .export_session_clone_bundle(request)
                .await
                .map_err(Into::into)
        })
    }

    fn import_session_clone_bundle(
        &self,
        request: MutationRequest<vibex_core::SessionCloneImportRequest>,
    ) -> BackendFuture<'_, vibex_core::SessionCloneImportResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .import_session_clone_bundle(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn usage_statistics(
        &self,
        request: AgentUsageStatisticsRequest,
    ) -> BackendFuture<'_, AgentUsageStatistics> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.usage();
            tokio::task::spawn_blocking(move || service.query_statistics(request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "agent_usage_query_task_failed",
                        "Agent usage query task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn agent_subscription_quota(
        &self,
        agent_id: AgentId,
        force_refresh: bool,
    ) -> BackendFuture<'_, vibex_core::AgentSubscriptionQuota> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.agent_quota();
            Ok(service.get_agent_quota(&agent_id, force_refresh).await)
        })
    }

    fn list_agent_subscription_quotas(
        &self,
        force_refresh: bool,
    ) -> BackendFuture<'_, vibex_core::AgentSubscriptionQuotaList> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.agent_quota();
            Ok(service.list_all_quotas(force_refresh).await)
        })
    }

    fn send_message(
        &self,
        request: MutationRequest<SendAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .send_message(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn continue_turn(
        &self,
        request: MutationRequest<ContinueAgentTurnRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .continue_turn(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn interrupt(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .interrupt(&request.payload)
                .await?;
            Ok(true)
        })
    }

    fn native_steering_supported(&self, session_id: VibexSessionId) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .native_steering_supported(&session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn steer_message(
        &self,
        request: MutationRequest<SteerAgentMessageRequest>,
    ) -> BackendFuture<'_, SteerAgentMessageResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            if runtime
                .bots()
                .get_bot_session_link(&request.payload.session_id)
                .map_err(crate::BackendError::from)?
                .is_some()
            {
                return runtime
                    .bots()
                    .steer_bot_message(request.payload, "You", "desktop_chat")
                    .await
                    .map_err(Into::into);
            }
            runtime
                .agent()
                .manager()
                .steer_message(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn resolve_permission(
        &self,
        request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let permission_request_id = request.payload.resolution.request_id.clone();
            let resolution_note = request.payload.resolution.note.clone();
            let item = runtime
                .agent()
                .manager()
                .resolve_permission(request.payload)
                .await?;
            runtime
                .management()
                .automation()
                .auto_resume_for_permission(&permission_request_id, resolution_note);
            Ok(item)
        })
    }

    fn resolve_elicitation(
        &self,
        request: MutationRequest<ResolveElicitationRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .resolve_elicitation(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn submit_ui_surface(
        &self,
        request: MutationRequest<SubmitUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .submit_ui_surface(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn dismiss_ui_surface(
        &self,
        request: MutationRequest<DismissUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .dismiss_ui_surface(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn read_ui_surface_html(
        &self,
        request: ReadUiSurfaceHtmlRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceHtmlResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .agent()
                .manager()
                .read_ui_surface_html(request)
                .map_err(Into::into)
        })
    }

    fn read_ui_surface_snapshot(
        &self,
        request: ReadUiSurfaceSnapshotRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceSnapshotResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .agent()
                .manager()
                .read_ui_surface_snapshot(request)
                .map_err(Into::into)
        })
    }

    fn set_ui_surface_pinned(
        &self,
        request: MutationRequest<SetUiSurfacePinnedRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .set_ui_surface_pinned(request.payload)
                .map_err(Into::into)
        })
    }

    fn proxy_mcp_app_bridge(
        &self,
        request: McpAppBridgeRequest,
    ) -> BackendFuture<'_, McpAppBridgeResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .mcp_app_bridge()
                .proxy_bridge(request)
                .await
                .map_err(Into::into)
        })
    }

    fn replace_user_message(
        &self,
        request: MutationRequest<ReplaceUserMessagePayload>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .vibex_use()
                .human_replace_user_message(request.payload, "human:local".to_string())
                .await
                .map_err(Into::into)
        })
    }

    fn rename_session(
        &self,
        request: MutationRequest<RenameAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .rename_session(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn archive_session(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .archive_session(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn unarchive_session(
        &self,
        request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .unarchive_session(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn list_archived_sessions(&self, limit: usize) -> BackendFuture<'_, Vec<AgentSession>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .list_archived_sessions(limit)
                .await
                .map_err(Into::into)
        })
    }

    fn list_archived_sessions_page(
        &self,
        limit: usize,
        offset: usize,
    ) -> BackendFuture<'_, vibex_core::ArchivedSessionPage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .list_archived_sessions_page(limit, offset)
                .await
                .map_err(Into::into)
        })
    }

    fn delete_session(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .delete_session(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .runtime_catalog()
                .list()
                .await
                .map_err(Into::into)
        })
    }

    fn probe_agent_runtime_options(
        &self,
        request: MutationRequest<AgentRuntimeOptionProbeRequest>,
    ) -> BackendFuture<'_, AgentRuntimeOptionProbeResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let result = runtime
                .agent()
                .runtime_catalog()
                .probe_agent(&request.payload.agent_id)
                .await?;
            Ok(AgentRuntimeOptionProbeResult {
                probed_agent_ids: result.probed_agent_ids,
                failed_agent_ids: result.failed_agent_ids,
                cached_agent_ids: result.cached_agent_ids,
            })
        })
    }

    fn list_agent_auth_contexts(&self) -> BackendFuture<'_, Vec<AgentAuthContext>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.agent().list_auth_contexts().map_err(Into::into)
        })
    }

    fn ensure_default_agent_auth_context(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthContext> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .ensure_default_auth_context(&request.payload)
                .map_err(Into::into)
        })
    }

    fn refresh_agent_auth_methods(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthCatalog> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .refresh_auth_methods(request.payload, None)
                .await
                .map_err(Into::into)
        })
    }

    fn list_agent_auth_methods(&self, agent_id: AgentId) -> BackendFuture<'_, AgentAuthCatalog> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .list_auth_methods(agent_id, None)
                .await
                .map_err(Into::into)
        })
    }

    fn logout_agent(&self, request: MutationRequest<AgentLogoutRequest>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .logout(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn discover_agent_owned_model_catalog(
        &self,
        request: AgentModelOwnedCatalogRequest,
    ) -> BackendFuture<'_, Vec<ProviderConfiguredModel>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .runtime_catalog()
                .discover_agent_owned_model_catalog(&request.agent_id, &request.provider_profile_id)
                .await
                .map_err(Into::into)
        })
    }

    fn discover_agent_commands(
        &self,
        request: AgentCommandDiscoverRequest,
    ) -> BackendFuture<'_, AgentCommandDiscovery> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            vibex_desktop_runtime::discover_composer_commands(
                &runtime.agent(),
                &runtime.files(),
                &runtime.providers(),
                Some(&runtime.vibex_use()),
                request,
            )
            .await
            .map_err(BackendError::from)
        })
    }

    fn session_token_usage(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::AgentTokenUsage>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent_token_usage_snapshot(&session_id)
                .map_err(Into::into)
        })
    }

    fn session_turn_token_usage(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentSessionTurnTokenUsage>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent_session_turn_token_usage(&session_id)
                .map_err(Into::into)
        })
    }

    fn execute_agent_command(
        &self,
        request: MutationRequest<AgentCommandExecuteRequest>,
    ) -> BackendFuture<'_, AgentCommandExecuteResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .manager()
                .execute_command(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn agent_message_submission(
        &self,
        request: GetMessageSubmissionRequest,
    ) -> BackendFuture<'_, MessageSubmissionState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .message_submission()
                .get_submission(&request)
                .map_err(Into::into)
        })
    }

    fn authenticate_agent(
        &self,
        request: MutationRequest<AgentAuthenticateRequest>,
    ) -> BackendFuture<'_, AgentAuthenticateResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .authenticate(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_agent_authentication(
        &self,
        request: MutationRequest<AgentAuthenticationCancelRequest>,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .cancel_authentication(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn update_agent_auth_environment(
        &self,
        request: MutationRequest<AgentAuthEnvironmentUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_agent_auth_environment(request.payload)
                .map_err(Into::into)
        })
    }

    fn authenticate_agent_context(
        &self,
        request: MutationRequest<AgentAuthContextAuthenticateRequest>,
    ) -> BackendFuture<'_, AgentAuthContextAuthenticateResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .authenticate_context(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn get_agent_authentication_operation(
        &self,
        operation_id: AgentAuthenticationOperationId,
    ) -> BackendFuture<'_, AgentAuthenticationOperation> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .authentication_operation(&operation_id)
                .map_err(Into::into)
        })
    }

    fn forward_agent_auth_callback(
        &self,
        request: MutationRequest<AgentAuthCallbackForwardRequest>,
    ) -> BackendFuture<'_, AgentAuthCallbackForwardResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .forward_agent_auth_callback(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_agent_context_authentication(
        &self,
        request: MutationRequest<AgentAuthContextCancelAuthenticationRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .cancel_context_authentication(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn verify_agent_auth_context(
        &self,
        request: MutationRequest<AgentAuthContextVerifyRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .verify_auth_context(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn refresh_agent_auth_models(
        &self,
        request: MutationRequest<AgentAuthContextRefreshModelsRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .refresh_auth_context_models(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn preview_agent_auth_logout(
        &self,
        auth_context_id: AgentAuthContextId,
    ) -> BackendFuture<'_, AgentAuthContextLogoutPreview> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .preview_auth_context_logout(&auth_context_id)
                .map_err(Into::into)
        })
    }

    fn logout_agent_auth_context(
        &self,
        request: MutationRequest<AgentAuthContextLogoutRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .logout_auth_context(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn runtime_selection(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .runtime_selection()
                .get_selection_state(&session_id)
                .map_err(Into::into)
        })
    }

    fn set_desired_runtime(
        &self,
        request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .runtime_selection()
                .set_desired_runtime(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_runtime_switch(
        &self,
        request: MutationRequest<CancelAgentSessionRuntimeSwitchRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .runtime_selection()
                .cancel_switch(request.payload)
                .await
                .map_err(Into::into)
        })
    }
}

/// A backend error for a sidebar change the authority would not make.
///
/// The stable code matches the one the Desktop's remote service answers with,
/// so a client recognises both without a second vocabulary.
/// Builds the gateway surface the Config Center renders.
///
/// The gateway owns no Provider list, so both the upstream summary and the
/// model list are read from the enabled route groups rather than from settings.
fn read_gateway_snapshot(
    runtime: &vibex_desktop_runtime::DesktopRuntime,
) -> vibex_core::VibexResult<GatewaySnapshot> {
    let service = runtime.model_gateway();
    let provider = runtime.providers().service();
    let settings = service.settings().map_err(vibex_core::VibexError::from)?;
    let runtime_state = service.runtime_state();
    let profiles = provider.list_model_provider_profiles()?;

    let mut upstreams = Vec::new();
    for upstream_id in provider.gateway_route_members().unwrap_or_default() {
        let Some(profile) = profiles.iter().find(|profile| profile.id == upstream_id) else {
            continue;
        };
        let keys = profile
            .credentials
            .iter()
            .map(|credential| vibex_core::GatewayKeySummary {
                credential_id: credential.id.clone(),
                display_name: credential.display_label(),
                masked_hint: credential.masked_hint.clone(),
                state: vibex_core::GatewayKeyState::Ready,
                used_tokens: 0,
                limits: settings.policy.account_limits.get(&credential.id).copied(),
                models: credential.models.clone(),
                proxy_url: credential.proxy_url.clone(),
            })
            .collect::<Vec<_>>();
        upstreams.push(vibex_core::GatewayUpstreamSummary {
            model_provider_profile_id: upstream_id.clone(),
            display_name: profile.display_name.clone(),
            model_count: profile
                .configured_models
                .iter()
                .filter(|model| model.enabled)
                .count(),
            keys,
        });
    }

    let models = provider
        .gateway_model_catalog()
        .unwrap_or_default()
        .into_iter()
        .map(|model| vibex_core::GatewayModelSummary {
            model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
            provider_name: model.display_name.clone(),
            model_id: model.model.clone(),
            display_id: model.display_id(),
            // The gateway decides what protocol to call a Provider; the
            // published entry keeps the capability namespace empty rather than
            // inventing one.
            wire_protocol_id: String::new(),
            route_id: model.route_id.clone(),
            source_count: model.source_count,
            model_count: model.model_count,
        })
        .collect::<Vec<_>>();

    Ok(GatewaySnapshot {
        settings,
        runtime: runtime_state,
        upstreams,
        models,
    })
}

/// Reads the gateway model catalogue as display ids.
fn gateway_catalog(
    provider: &vibex_config_switch::ProviderConfigService,
) -> vibex_core::VibexResult<Vec<String>> {
    Ok(provider
        .gateway_model_catalog()?
        .into_iter()
        .map(|model| model.display_id())
        .collect())
}

/// Re-publishes the gateway catalogue into every bound Agent's hidden Profile.
///
/// The Profile is where a session reads its selectable models, and it is a copy
/// of the catalogue rather than a live view. A route write therefore reaches a
/// session only once this runs: without it a group exists in the database, is
/// bound to its Agents, and still never appears in the model picker, because the
/// Profile it would be selected through was last written before the group did.
///
/// A runtime with no bound listener has nothing to publish, so its hidden
/// Profiles are removed instead — the same rule the gateway switch follows.
fn refresh_gateway_catalog(
    runtime: &vibex_desktop_runtime::DesktopRuntime,
) -> vibex_core::VibexResult<()> {
    let service = runtime.model_gateway();
    let provider = runtime.providers().service();
    service.invalidate_snapshot();
    match service.base_url() {
        Some(base_url) => {
            provider.refresh_gateway_profiles(&base_url, &gateway_catalog(&provider)?)
        }
        None => provider.deactivate_gateway_profiles(),
    }
    .map(|_| ())
}

fn sidebar_mutation_error(code: &'static str, message: &'static str) -> BackendError {
    BackendError::failed(code, message)
}

fn sidebar_state_error(error: vibex_desktop_model::UiStateError) -> BackendError {
    BackendError::failed("sidebar_organization_unreadable", error.to_string())
}

impl SidebarBackend for NativeBackend {
    fn sidebar_organization(&self) -> BackendFuture<'_, RemoteSidebarOrganizationSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            // The arrangement belongs to the Desktop shell, which is not
            // running here: this process holds the home lock, so the file the
            // shell writes is the user's arrangement and nobody is editing it
            // behind our back.
            let store = UiStateStore::new(runtime.ui_state_path());
            let state = store.load_read_only().map_err(sidebar_state_error)?;
            let mut snapshot =
                SidebarOrganizationView::from_desktop_ui_state(&state.state).to_remote();
            snapshot.vibex_bot_enabled = state.state.bot_sidebar.enabled;
            snapshot.repo_hub_enabled = true;
            snapshot.workflows_enabled = state.state.developer.workflows_beta;
            Ok(snapshot)
        })
    }

    fn mutate_sidebar_organization(
        &self,
        mut mutation: RemoteSidebarOrganizationMutation,
        expected_revision: Option<u64>,
    ) -> BackendFuture<'_, RemoteSidebarOrganizationSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let ui_state_path = runtime.ui_state_path();
            if let Some(home_dir) = ui_state_path.parent() {
                vibex_desktop_runtime::materialize_sidebar_mutation_data_image_attachments(
                    home_dir,
                    &mut mutation,
                );
            }
            let store = UiStateStore::new(ui_state_path);
            let mut state = store.load_read_only().map_err(sidebar_state_error)?.state;
            let mut view = SidebarOrganizationView::from_desktop_ui_state(&state);
            if expected_revision.is_some_and(|revision| revision != view.revision) {
                return Err(sidebar_mutation_error(
                    "remote_sidebar_organization_stale_revision",
                    "the sidebar changed since this client rendered it",
                ));
            }
            // Folding only changes UI-state flags. Listing sessions also
            // scans their timelines for recency, so it must not delay a fold
            // just to build membership maps the mutation never reads. A send
            // time is the same kind of change: it names the queue entry and
            // nothing about the tree.
            let sessions = match &mutation {
                RemoteSidebarOrganizationMutation::SetFolderCollapsed { .. }
                | RemoteSidebarOrganizationMutation::ArchiveFolder { .. }
                | RemoteSidebarOrganizationMutation::SetProjectCollapsed { .. }
                | RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed { .. }
                | RemoteSidebarOrganizationMutation::SetGroupCollapsed { .. }
                | RemoteSidebarOrganizationMutation::ArchiveGroup { .. }
                | RemoteSidebarOrganizationMutation::SetScheduledSend { .. }
                | RemoteSidebarOrganizationMutation::SetQueuedSend { .. }
                | RemoteSidebarOrganizationMutation::RemoveQueuedSend { .. }
                | RemoteSidebarOrganizationMutation::SetQueuePaused { .. }
                | RemoteSidebarOrganizationMutation::SetQueueManual { .. }
                | RemoteSidebarOrganizationMutation::EnqueueQueuedSend { .. }
                | RemoteSidebarOrganizationMutation::MoveQueuedSend { .. }
                | RemoteSidebarOrganizationMutation::SendQueuedSendNow { .. } => Vec::new(),
                _ => runtime.agent().list_sessions(false).await?,
            };
            let session_projects = sessions
                .iter()
                .map(|session| {
                    (
                        session.id.as_str().to_string(),
                        session.project_id.as_str().to_string(),
                    )
                })
                .collect();
            let session_workspaces = sessions
                .iter()
                .map(|session| {
                    (
                        session.id.as_str().to_string(),
                        session.workspace_id.as_str().to_string(),
                    )
                })
                .collect();
            let folder_id = vibex_core::RequestId::new().to_string();
            let group_id = vibex_core::RequestId::new().to_string();
            match view.apply_remote(
                &mutation,
                &session_projects,
                &session_workspaces,
                &folder_id,
                &group_id,
            ) {
                // A deadline lands in the queue the file holds rather than in
                // the tree, so it is written where it lives. Nobody is running
                // the clock that would release it here: the shell that owns the
                // queue keeps its own, and this is the arrangement it will read
                // when it comes back.
                Ok(SidebarMutationOutcome::Applied(effect)) => {
                    if effect.scheduled
                        && let RemoteSidebarOrganizationMutation::SetScheduledSend {
                            session_id,
                            message_id,
                            scheduled_at_ms,
                        } = &mutation
                    {
                        vibex_desktop_model::set_queued_send_schedule(
                            &mut state.composer.queue,
                            session_id,
                            *message_id,
                            *scheduled_at_ms,
                        );
                    }
                }
                Ok(SidebarMutationOutcome::AlreadyApplied) => {}
                Err(rejection) => {
                    return Err(sidebar_mutation_error(
                        rejection.stable_code(),
                        rejection.message(),
                    ));
                }
            }
            // A removal is the one queue change that cannot be expressed by
            // rewriting the published entries: the entry is gone, so writing it
            // back with edited fields would resurrect the message the reader
            // deleted. Pauses are live state and have no persisted form; the
            // send mode is written back by `apply_to_desktop_ui_state` from the
            // published set, which is where a shell that took the home over can
            // find it.
            match &mutation {
                RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                    session_id,
                    message_id,
                } => {
                    state.composer.queue.retain(|entry| {
                        !(entry.session_id == *session_id && entry.id == *message_id)
                    });
                }
                // A message a client handed over has to be written where this
                // shell's queue is read from, or the next launch would lose it
                // and the reader would have written a message nothing sends.
                RemoteSidebarOrganizationMutation::EnqueueQueuedSend {
                    session_id,
                    text,
                    attachments,
                    mentions,
                    desired_runtime,
                } => {
                    // Prefer an explicit runtime selection, then the session's
                    // durable runtime selection, then the shell default so
                    // headless servers can queue messages even when no desktop
                    // composer default has been saved yet.
                    let desired_runtime = desired_runtime
                        .clone()
                        .or_else(|| {
                            VibexSessionId::parse(session_id)
                                .ok()
                                .and_then(|id| {
                                    runtime
                                        .agent()
                                        .runtime_selection()
                                        .get_selection_state(&id)
                                        .ok()
                                })
                                .map(|selection| selection.desired)
                        })
                        .or_else(|| state.composer.default_runtime_selection.clone());
                    let Some(desired_runtime) = desired_runtime else {
                        return Err(sidebar_mutation_error(
                            "composer_queue_runtime_unavailable",
                            "the session's runtime selection is not ready to queue a message",
                        ));
                    };
                    let id = state
                        .composer
                        .queue
                        .iter()
                        .map(|entry| entry.id)
                        .max()
                        .unwrap_or(0)
                        .saturating_add(1);
                    state
                        .composer
                        .queue
                        .push(vibex_desktop_model::ComposerQueueEntry {
                            id,
                            session_id: session_id.clone(),
                            desired_runtime,
                            text: text.clone(),
                            attachments: attachments.clone(),
                            mentions: mentions.clone(),
                            command: None,
                            scheduled_at_ms: None,
                            // Minted with the entry, so a hand-back that
                            // replays this message is the same submission
                            // instead of a second one.
                            dispatch_key: Some(format!(
                                "queued:{}",
                                vibex_core::RequestId::new().as_str()
                            )),
                        });
                }
                RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                    session_id,
                    text,
                    attachments,
                    mentions,
                    scheduled_at_ms,
                    desired_runtime,
                } => {
                    let desired_runtime = desired_runtime
                        .clone()
                        .or_else(|| {
                            VibexSessionId::parse(session_id)
                                .ok()
                                .and_then(|id| {
                                    runtime
                                        .agent()
                                        .runtime_selection()
                                        .get_selection_state(&id)
                                        .ok()
                                })
                                .map(|selection| selection.desired)
                        })
                        .or_else(|| state.composer.default_runtime_selection.clone());
                    let Some(desired_runtime) = desired_runtime else {
                        return Err(sidebar_mutation_error(
                            "composer_queue_runtime_unavailable",
                            "the session's runtime selection is not ready to schedule a message",
                        ));
                    };
                    let id = state
                        .composer
                        .queue
                        .iter()
                        .map(|entry| entry.id)
                        .max()
                        .unwrap_or(0)
                        .saturating_add(1);
                    state
                        .composer
                        .queue
                        .push(vibex_desktop_model::ComposerQueueEntry {
                            id,
                            session_id: session_id.clone(),
                            desired_runtime,
                            text: text.clone(),
                            attachments: attachments.clone(),
                            mentions: mentions.clone(),
                            command: None,
                            scheduled_at_ms: Some(*scheduled_at_ms),
                            dispatch_key: Some(format!(
                                "queued:{}",
                                vibex_core::RequestId::new().as_str()
                            )),
                        });
                }
                RemoteSidebarOrganizationMutation::MoveQueuedSend {
                    session_id,
                    message_id,
                    before_message_id,
                } => {
                    vibex_desktop_model::move_queued_send_relative(
                        &mut state.composer.queue,
                        session_id,
                        *message_id,
                        *before_message_id,
                    );
                }
                _ => {}
            }
            view.apply_to_desktop_ui_state(&mut state);
            store.save(&state).map_err(sidebar_state_error)?;
            let sessions_to_archive = match &mutation {
                RemoteSidebarOrganizationMutation::ArchiveFolder { folder_id } => view
                    .organization
                    .archived_folder_descendant_session_ids(folder_id),
                RemoteSidebarOrganizationMutation::ArchiveGroup { group_id } => view
                    .organization
                    .archived_groups
                    .get(group_id)
                    .map(|archived| archived.group.member_session_ids.clone())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            for session_id in sessions_to_archive {
                if let Ok(parsed) = VibexSessionId::parse(&session_id) {
                    let _ = runtime.agent().manager().archive_session(&parsed).await;
                }
            }
            // Answer with the arrangement as it now reads, not with the one
            // this call happened to hold: saving normalizes, and a snapshot
            // carrying a pre-normalization revision would be refused as stale
            // by the very next change — a reader would have to press twice for
            // every collapse.
            let saved = store.load_read_only().map_err(sidebar_state_error)?;
            let mut snapshot =
                SidebarOrganizationView::from_desktop_ui_state(&saved.state).to_remote();
            snapshot.vibex_bot_enabled = saved.state.bot_sidebar.enabled;
            snapshot.repo_hub_enabled = true;
            snapshot.workflows_enabled = saved.state.developer.workflows_beta;
            Ok(snapshot)
        })
    }
}

impl WorkspaceBackend for NativeBackend {
    fn list_workspaces(&self) -> BackendFuture<'_, Vec<WorkspaceSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .workspace()
                .list()
                .map(|workspaces| {
                    workspaces
                        .into_iter()
                        .map(|(project, workspace)| WorkspaceSummary {
                            project,
                            workspace,
                            git_branch: None,
                        })
                        .collect()
                })
                .map_err(Into::into)
        })
    }

    fn open_workspace(
        &self,
        request: MutationRequest<OpenWorkspaceRequest>,
    ) -> BackendFuture<'_, WorkspaceSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .workspace()
                .open(&request.payload)
                .map(|(project, workspace)| WorkspaceSummary {
                    project,
                    workspace,
                    git_branch: None,
                })
                .map_err(Into::into)
        })
    }

    fn get_workspace(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, WorkspaceSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .workspace()
                .get(&workspace_id)
                .map(|(project, workspace)| WorkspaceSummary {
                    project,
                    workspace,
                    git_branch: None,
                })
                .map_err(Into::into)
        })
    }

    fn delete_workspace(&self, request: MutationRequest<WorkspaceId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .workspace()
                .delete_workspace(&request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_project(&self, request: MutationRequest<ProjectId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .workspace()
                .delete_project(&request.payload)
                .map_err(Into::into)
        })
    }

    fn rename_project(
        &self,
        request: MutationRequest<RenameProjectRequest>,
    ) -> BackendFuture<'_, ProjectRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .workspace()
                .rename_project(&request.payload.project_id, &request.payload.name)
                .map_err(Into::into)
        })
    }

    fn ensure_temporary_session_root(&self) -> BackendFuture<'_, String> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            temporary_session_root().map_err(BackendError::from)
        })
    }
}

#[cfg(unix)]
fn current_euid() -> u32 {
    vibex_core::workspace::current_effective_uid()
}

fn non_empty_absolute_dir(raw: Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    raw.filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(unix)]
fn ensure_private_user_base_dir(dir: &std::path::Path, euid: u32) -> vibex_core::VibexResult<()> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};

    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                return Err(vibex_core::VibexError::storage(
                    "temporary_workspace_create_failed",
                    "temporary session workspace base must be a user-owned real directory",
                )
                .with_diagnostic("path", dir.display().to_string()));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(dir).map_err(|create_err| {
                vibex_core::VibexError::storage(
                    "temporary_workspace_create_failed",
                    "failed to create temporary session workspace base",
                )
                .with_diagnostic("path", dir.display().to_string())
                .with_diagnostic("error", create_err.to_string())
            })?;
            let meta = std::fs::symlink_metadata(dir).map_err(|meta_err| {
                vibex_core::VibexError::storage(
                    "temporary_workspace_create_failed",
                    "failed to verify temporary session workspace base",
                )
                .with_diagnostic("path", dir.display().to_string())
                .with_diagnostic("error", meta_err.to_string())
            })?;
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                return Err(vibex_core::VibexError::storage(
                    "temporary_workspace_create_failed",
                    "temporary session workspace base must be a user-owned real directory",
                )
                .with_diagnostic("path", dir.display().to_string()));
            }
        }
        Err(error) => {
            return Err(vibex_core::VibexError::storage(
                "temporary_workspace_create_failed",
                "failed to inspect temporary session workspace base",
            )
            .with_diagnostic("path", dir.display().to_string())
            .with_diagnostic("error", error.to_string()));
        }
    }

    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
        vibex_core::VibexError::storage(
            "temporary_workspace_create_failed",
            "failed to secure temporary session workspace base permissions",
        )
        .with_diagnostic("path", dir.display().to_string())
        .with_diagnostic("error", error.to_string())
    })
}

fn resolve_temporary_session_root_path(
    vibex_home: Option<std::ffi::OsString>,
    tmpdir: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    fallback_temp: std::path::PathBuf,
) -> (std::path::PathBuf, Option<std::path::PathBuf>) {
    if let Some(vibex_home) = non_empty_absolute_dir(vibex_home) {
        return (vibex_home.join("tmp").join("vibex").join("sessions"), None);
    }

    if let Some(tmpdir) = non_empty_absolute_dir(tmpdir) {
        #[cfg(unix)]
        {
            let user_base = tmpdir.join(format!("vibex-{}", current_euid()));
            return (user_base.join("vibex").join("sessions"), Some(user_base));
        }
        #[cfg(not(unix))]
        {
            return (tmpdir.join("vibex").join("sessions"), None);
        }
    }

    if let Some(home) = non_empty_absolute_dir(home)
        && home.is_dir()
    {
        return (
            home.join(".vibex")
                .join("tmp")
                .join("vibex")
                .join("sessions"),
            None,
        );
    }

    #[cfg(unix)]
    {
        let user_base = fallback_temp.join(format!("vibex-{}", current_euid()));
        (user_base.join("vibex").join("sessions"), Some(user_base))
    }
    #[cfg(not(unix))]
    {
        (fallback_temp.join("vibex").join("sessions"), None)
    }
}

fn temporary_session_root_from(
    vibex_home: Option<std::ffi::OsString>,
    tmpdir: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    fallback_temp: std::path::PathBuf,
) -> vibex_core::VibexResult<String> {
    let (root, private_base) =
        resolve_temporary_session_root_path(vibex_home, tmpdir, home, fallback_temp);
    #[cfg(unix)]
    if let Some(user_base) = private_base.as_deref() {
        ensure_private_user_base_dir(user_base, current_euid())?;
    }
    #[cfg(not(unix))]
    let _ = private_base;

    let resolved = vibex_core::workspace::ensure_temporary_session_root(&root)?;
    if !vibex_core::workspace::is_temporary_session_root(std::path::Path::new(&resolved)) {
        return Err(vibex_core::VibexError::storage(
            "temporary_workspace_canonicalize_failed",
            "resolved temporary session workspace does not preserve vibex/sessions shape",
        )
        .with_diagnostic("path", resolved));
    }
    Ok(resolved)
}

/// Creates and resolves the authority's temporary session root.
fn temporary_session_root() -> vibex_core::VibexResult<String> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    temporary_session_root_from(
        std::env::var_os("VIBEX_HOME"),
        std::env::var_os("TMPDIR"),
        home,
        std::env::temp_dir(),
    )
}

impl FileBackend for NativeBackend {
    fn resolve_local_path(
        &self,
        workspace_id: WorkspaceId,
        path: String,
    ) -> BackendFuture<'_, Option<std::path::PathBuf>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .files()
                .resolve_existing_path(&workspace_id, &path)
                .map(Some)
                .map_err(Into::into)
        })
    }

    fn file_tree(&self, request: FileTreeRequest) -> BackendFuture<'_, Vec<FileTreeEntry>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .files()
                .list_native_tree(&request)
                .map_err(Into::into)
        })
    }

    fn search_files(&self, request: FileSearchRequest) -> BackendFuture<'_, Vec<FileSearchResult>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.files().search(&request).map_err(Into::into)
        })
    }

    fn read_file(&self, request: FileReadRequest) -> BackendFuture<'_, FileReadResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.files().read(&request).map_err(Into::into)
        })
    }

    fn read_file_hex_slice(
        &self,
        request: FileHexSliceRequest,
    ) -> BackendFuture<'_, FileHexSliceResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.files().read_hex_slice(&request).map_err(Into::into)
        })
    }

    fn read_file_lines_window(
        &self,
        request: FileLinesWindowRequest,
    ) -> BackendFuture<'_, FileLinesWindowResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .files()
                .read_lines_window(&request)
                .map_err(Into::into)
        })
    }

    fn read_file_bytes(
        &self,
        workspace_id: WorkspaceId,
        path: String,
        max_bytes: usize,
    ) -> BackendFuture<'_, Vec<u8>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .files()
                .read_bytes(&workspace_id, &path, max_bytes)
                .map_err(Into::into)
        })
    }

    fn write_file(
        &self,
        request: MutationRequest<FileWriteRequest>,
    ) -> BackendFuture<'_, FileReadResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.files().write(&request.payload).map_err(Into::into)
        })
    }

    fn write_file_bytes(
        &self,
        request: MutationRequest<vibex_core::FileWriteBytesRequest>,
    ) -> BackendFuture<'_, vibex_core::FileWriteBytesResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .files()
                .write_bytes(&request.payload)
                .map_err(Into::into)
        })
    }

    fn create_directory(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .files()
                .create_directory(&request.payload)
                .map_err(Into::into)
        })
    }

    fn copy_path(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.files().copy(&request.payload).map_err(Into::into)
        })
    }

    fn rename_path(
        &self,
        request: MutationRequest<FileMutationRequest>,
    ) -> BackendFuture<'_, FileTreeEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.files().rename(&request.payload).map_err(Into::into)
        })
    }

    fn delete_path(&self, request: MutationRequest<FileMutationRequest>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.files().delete(&request.payload).map_err(Into::into)
        })
    }
}

impl GitBackend for NativeBackend {
    fn git_status(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            // `status` spawns `git status` and waits for it; on an async worker
            // that blocks every other task sharing the thread.
            tokio::task::spawn_blocking(move || git.status(&workspace_id))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_status_task_failed",
                        "the git status task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_diff(&self, request: GitDiffRequest) -> BackendFuture<'_, GitDiffResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            tokio::task::spawn_blocking(move || git.diff(&request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_diff_task_failed",
                        "the git diff task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_blame(
        &self,
        request: vibex_core::GitBlameRequest,
    ) -> BackendFuture<'_, vibex_core::GitBlameResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            tokio::task::spawn_blocking(move || git.blame(&request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_blame_task_failed",
                        "the git blame task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_apply_patch(
        &self,
        request: MutationRequest<vibex_core::GitApplyPatchRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            let payload = request.payload;
            tokio::task::spawn_blocking(move || git.apply_patch(&payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_apply_patch_task_failed",
                        "the git apply patch task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_worktree_eligibility(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitProjectEligibility> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            // `project_git_eligibility` opens SQLite and spawns `git`
            // subprocesses; running it on `spawn_blocking` keeps Tokio async
            // workers responsive for event streams and UI pumps.
            tokio::task::spawn_blocking(move || git.project_git_eligibility(&workspace_id))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_worktree_eligibility_task_failed",
                        "the git worktree eligibility task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitWorktreeLifecycleSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            // `worktree_snapshot` opens SQLite and probes `git` worktree state;
            // keep it off async worker threads.
            tokio::task::spawn_blocking(move || git.worktree_snapshot(&workspace_id))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_worktree_snapshot_task_failed",
                        "the git worktree snapshot task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_worktree_create(
        &self,
        request: MutationRequest<GitWorktreeCreateRequest>,
    ) -> BackendFuture<'_, GitWorktreeCreateResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            if let Some(expected_revision) = request.expected_revision.as_deref() {
                let eligibility = runtime
                    .git()
                    .project_git_eligibility(&request.payload.workspace_id)?;
                if eligibility.revision != expected_revision {
                    return Err(BackendError::conflict(
                        "worktree_eligibility_stale",
                        "project Git eligibility changed before worktree creation",
                    ));
                }
            }
            let context = WorktreeCreateContext::new(request.request_id, request.idempotency_key);
            runtime
                .git()
                .worktree_create_with_context(&request.payload, context)
                .map_err(Into::into)
        })
    }

    fn git_worktree_readiness(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, Option<GitWorktreeReadinessRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_readiness(&workspace_id)
                .map_err(Into::into)
        })
    }

    fn git_worktree_set_readiness(
        &self,
        request: MutationRequest<GitWorktreeReadinessRequest>,
    ) -> BackendFuture<'_, GitWorktreeReadinessRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_set_readiness(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_merge_plan(
        &self,
        request: GitWorktreeMergeRequest,
    ) -> BackendFuture<'_, GitWorktreeMergePlan> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_merge_plan(&request)
                .map_err(Into::into)
        })
    }

    fn git_worktree_merge(
        &self,
        request: MutationRequest<GitWorktreeMergeRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_merge(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_resolve_conflict(
        &self,
        request: MutationRequest<GitWorktreeConflictResolveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_resolve_conflict(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_stage_conflicts(
        &self,
        request: MutationRequest<GitWorktreeConflictStageRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_stage_conflicts(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_bind_assistance_session(
        &self,
        request: MutationRequest<GitWorktreeAssistanceSessionRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_bind_assistance_session(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_continue_merge(
        &self,
        request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_continue_merge(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_abort_merge(
        &self,
        request: MutationRequest<GitWorktreeOperationRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_abort_merge(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_archive_preflight(
        &self,
        request: GitWorktreeArchiveRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_archive_preflight(&request)
                .map_err(Into::into)
        })
    }

    fn git_worktree_archive(
        &self,
        request: MutationRequest<GitWorktreeArchiveRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_archive(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_restore_preflight(
        &self,
        request: GitWorktreeRestoreRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_restore_preflight(&request)
                .map_err(Into::into)
        })
    }

    fn git_worktree_restore(
        &self,
        request: MutationRequest<GitWorktreeRestoreRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_restore(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_worktree_discard_preflight(
        &self,
        request: GitWorktreeDiscardRequest,
    ) -> BackendFuture<'_, GitWorktreeDestructivePreflight> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_discard_preflight(&request)
                .map_err(Into::into)
        })
    }

    fn git_worktree_discard(
        &self,
        request: MutationRequest<GitWorktreeDiscardRequest>,
    ) -> BackendFuture<'_, GitWorktreeOperationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_discard(&request.payload)
                .map_err(Into::into)
        })
    }

    fn stage(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.git().stage(&request.payload).map_err(Into::into)
        })
    }

    fn unstage(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.git().unstage(&request.payload).map_err(Into::into)
        })
    }

    fn commit(
        &self,
        request: MutationRequest<GitCommitRequest>,
    ) -> BackendFuture<'_, GitCommitResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.git().commit(&request.payload).map_err(Into::into)
        })
    }

    fn git_history(&self, request: GitHistoryRequest) -> BackendFuture<'_, GitHistoryResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.git().history(&request).map_err(Into::into)
        })
    }

    fn git_commit_detail(
        &self,
        request: GitCommitDetailRequest,
    ) -> BackendFuture<'_, GitCommitDetail> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.git().commit_detail(&request).map_err(Into::into)
        })
    }

    fn git_branch_list(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitBranchListResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            // Listing branches runs `git rev-list` per branch; keep it off the
            // async workers.
            tokio::task::spawn_blocking(move || git.branch_list(&workspace_id))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_branch_list_task_failed",
                        "the git branch list task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_branch_checkout(
        &self,
        request: MutationRequest<vibex_core::GitBranchCheckoutRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            tokio::task::spawn_blocking(move || git.branch_checkout(&request.payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_branch_checkout_task_failed",
                        "the branch checkout task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_branch_create(
        &self,
        request: MutationRequest<vibex_core::GitBranchCreateRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            tokio::task::spawn_blocking(move || git.branch_create(&request.payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_branch_create_task_failed",
                        "the branch create task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_branch_delete(
        &self,
        request: MutationRequest<vibex_core::GitBranchDeleteRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            tokio::task::spawn_blocking(move || git.branch_delete(&request.payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_branch_delete_task_failed",
                        "the branch delete task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_branch_rename(
        &self,
        request: MutationRequest<vibex_core::GitBranchRenameRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let git = runtime.git();
            tokio::task::spawn_blocking(move || git.branch_rename(&request.payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "git_branch_rename_task_failed",
                        "the branch rename task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn git_worktree_rename_branch(
        &self,
        workspace_id: WorkspaceId,
        new_branch: String,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .worktree_rename_branch(&workspace_id, &new_branch)
                .map_err(Into::into)
        })
    }

    fn git_revert(
        &self,
        request: MutationRequest<GitStageRequest>,
    ) -> BackendFuture<'_, GitStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.git().revert(&request.payload).map_err(Into::into)
        })
    }

    fn git_remote_action(
        &self,
        request: MutationRequest<GitRemoteActionRequest>,
    ) -> BackendFuture<'_, GitRemoteActionResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .git()
                .remote_action(&request.payload)
                .map_err(Into::into)
        })
    }

    fn git_merge(
        &self,
        request: MutationRequest<GitMergeRequest>,
    ) -> BackendFuture<'_, GitMergeResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.git().merge(&request.payload).map_err(Into::into)
        })
    }

    fn git_rebase(
        &self,
        request: MutationRequest<GitRebaseRequest>,
    ) -> BackendFuture<'_, GitRebaseResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime.git().rebase(&request.payload).map_err(Into::into)
        })
    }

    fn git_stash(
        &self,
        request: MutationRequest<GitStashRequest>,
    ) -> BackendFuture<'_, GitStashResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            if request.payload.action != GitStashAction::List {
                request.validate()?;
                runtime.ensure_accepting_actions()?;
            }
            runtime.git().stash(&request.payload).map_err(Into::into)
        })
    }

    fn git_stash_detail(
        &self,
        request: GitStashDetailRequest,
    ) -> BackendFuture<'_, GitStashDetail> {
        let runtime = self.runtime.clone();
        Box::pin(async move { runtime.git().stash_detail(&request).map_err(Into::into) })
    }
}

struct NativeTerminalSubscription {
    terminals: TerminalHandle,
    terminal_id: TerminalId,
    next_sequence: i64,
    last_dropped_frames: u64,
}

impl TerminalFrameSubscription for NativeTerminalSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<TerminalFrameBatch>> {
        Box::pin(async move {
            let mut reset_required = false;
            loop {
                let requested_sequence = self.next_sequence;
                let snapshot = self
                    .terminals
                    .manager()
                    .raw_snapshot_from(&self.terminal_id, requested_sequence)
                    .map_err(BackendError::from)?;
                let first_sequence = snapshot.chunks.first().map(|chunk| chunk.sequence);
                reset_required |= terminal_frame_reset_required(
                    requested_sequence,
                    snapshot.next_sequence,
                    first_sequence,
                    snapshot.dropped_chunks,
                    self.last_dropped_frames,
                );
                let frames = snapshot
                    .chunks
                    .into_iter()
                    .map(|chunk| TerminalFrame {
                        sequence: chunk.sequence,
                        bytes: chunk.data,
                    })
                    .collect::<Vec<_>>();
                self.next_sequence = snapshot.next_sequence;
                self.last_dropped_frames = snapshot.dropped_chunks;
                if !frames.is_empty() {
                    return Ok(Some(TerminalFrameBatch {
                        terminal_id: self.terminal_id.clone(),
                        frames,
                        next_sequence: self.next_sequence,
                        dropped_frames: self.last_dropped_frames,
                        reset_required,
                    }));
                }
                if snapshot.session.status != TerminalStatus::Running {
                    return Ok(None);
                }
                tokio::time::sleep(Duration::from_millis(16)).await;
            }
        })
    }
}

fn terminal_frame_reset_required(
    requested_sequence: i64,
    server_next_sequence: i64,
    first_sequence: Option<i64>,
    dropped_frames: u64,
    previous_dropped_frames: u64,
) -> bool {
    requested_sequence > server_next_sequence
        || first_sequence.is_some_and(|sequence| sequence > requested_sequence)
        || dropped_frames > previous_dropped_frames
}

impl TerminalBackend for NativeBackend {
    fn list_terminals(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, Vec<TerminalSession>> {
        let runtime = self.runtime.clone();
        Box::pin(async move { runtime.list_terminals(&workspace_id).map_err(Into::into) })
    }

    fn create_terminal(
        &self,
        request: MutationRequest<TerminalCreateRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            let workspace = runtime.workspace().get(&request.payload.workspace_id)?.1;
            runtime
                .create_terminal(workspace.root_path, request.payload)
                .map_err(Into::into)
        })
    }

    fn terminal_snapshot(&self, terminal_id: TerminalId) -> BackendFuture<'_, TerminalSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .terminals()
                .manager()
                .snapshot(&terminal_id)
                .map_err(Into::into)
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
        self.runtime.ensure_accepting_actions()?;
        Ok(Box::new(NativeTerminalSubscription {
            terminals: self.runtime.terminals(),
            terminal_id,
            next_sequence,
            last_dropped_frames: 0,
        }))
    }

    fn write_terminal(
        &self,
        request: MutationRequest<TerminalWriteRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .terminals()
                .manager()
                .write(&request.payload)
                .map_err(Into::into)
        })
    }

    fn resize_terminal(
        &self,
        request: MutationRequest<TerminalResizeRequest>,
    ) -> BackendFuture<'_, TerminalSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .terminals()
                .manager()
                .resize(&request.payload)
                .map_err(Into::into)
        })
    }

    fn close_terminal(
        &self,
        request: MutationRequest<TerminalId>,
    ) -> BackendFuture<'_, TerminalSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.kill_terminal(&request.payload).map_err(Into::into)
        })
    }
}

/// Frame subscription for the embedded browser.
///
/// This seam is not wired to `DesktopRuntime::browser()` yet, so the type is not
/// handed out until that wiring lands; it is kept here so the seam already has
/// the concrete subscription it will return. Once constructed it ends
/// immediately instead of blocking, because a tab that is not screencasting has
/// no frames to wait for.
pub struct NativeBrowserSubscription {
    runtime: Arc<DesktopRuntime>,
    tab_id: BrowserTabId,
    quality: BrowserCaptureQuality,
    next_sequence: u64,
    /// Held only while frames are being taken. The frame pump is cancelled by
    /// dropping it, which is the same idiom the terminal subscription uses.
    subscription: Option<vibex_browser::BrowserFrameSubscription>,
    dropped_frames: u64,
}

impl NativeBrowserSubscription {
    /// The tab this subscription streams frames for.
    pub fn tab_id(&self) -> &BrowserTabId {
        &self.tab_id
    }
}

impl BrowserFrameSubscription for NativeBrowserSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<BrowserFrameBatch>> {
        Box::pin(async move {
            if self.subscription.is_none() {
                let service = self.runtime.browser().service().clone();
                self.subscription =
                    Some(service.subscribe_frames(&self.tab_id, self.quality).await?);
            }
            let Some(subscription) = self.subscription.as_mut() else {
                return Ok(None);
            };
            // Latest-value semantics: the caller always receives the freshest
            // frame, and frames that arrived while it was busy are counted as
            // dropped rather than queued. A client that fell behind therefore
            // has to resynchronise, which `reset_required` reports.
            let Some(frame) = subscription.next().await else {
                self.subscription = None;
                return Ok(None);
            };
            let reset_required =
                frame.sequence > self.next_sequence.saturating_add(1) && self.next_sequence != 0;
            self.next_sequence = frame.sequence;
            self.dropped_frames = subscription.dropped_frames();
            Ok(Some(BrowserFrameBatch {
                tab_id: self.tab_id.clone(),
                next_sequence: frame.sequence.saturating_add(1),
                dropped_frames: self.dropped_frames,
                reset_required,
                frame: Some(frame),
            }))
        })
    }
}

/// Browser seam for the desktop runtime.
///
/// The runtime owns the browser process, the CDP connection and the ledger;
/// this block only forwards. Every method goes through `DesktopRuntime::browser`
/// so the panel, the backend facade and the remote gateway all see one
/// authority.
impl BrowserBackend for NativeBackend {
    fn browser_availability(&self) -> BackendFuture<'_, BrowserAvailability> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.browser().service().availability().await)
        })
    }

    fn list_browser_sessions(&self) -> BackendFuture<'_, Vec<BrowserSession>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.browser().service().sessions().await)
        })
    }

    fn browser_session_snapshot(
        &self,
        session_id: BrowserSessionId,
    ) -> BackendFuture<'_, BrowserSessionSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .session_snapshot(&session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn browser_ledger(
        &self,
        session_id: BrowserSessionId,
    ) -> BackendFuture<'_, Vec<BrowserActionRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.browser().service().ledger(&session_id).await)
        })
    }

    fn ensure_browser_session(
        &self,
        request: MutationRequest<BrowserSessionOpenRequest>,
    ) -> BackendFuture<'_, BrowserSessionId> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let payload = request.payload;
            // The key is the isolation boundary: an Agent session and a
            // workspace panel never share tabs by accident.
            let key = match (&payload.agent_session_id, &payload.workspace_id) {
                (Some(agent_session_id), _) => {
                    vibex_browser::BrowserSessionKey::Agent(agent_session_id.clone())
                }
                (None, Some(workspace_id)) => {
                    vibex_browser::BrowserSessionKey::Workspace(workspace_id.clone())
                }
                (None, None) => vibex_browser::BrowserSessionKey::Anonymous,
            };
            runtime
                .browser()
                .service()
                .ensure_session(key, payload.workspace_id)
                .await
                .map_err(Into::into)
        })
    }

    fn create_browser_tab(
        &self,
        request: MutationRequest<BrowserTabOpenRequest>,
    ) -> BackendFuture<'_, BrowserTab> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let payload = request.payload;
            let service = runtime.browser().service().clone();
            let tab_id = service
                .create_tab(
                    &payload.session_id,
                    payload.url.as_deref(),
                    vibex_core::BrowserTabOwner::User,
                )
                .await?;
            let snapshot = service.session_snapshot(&payload.session_id).await?;
            snapshot
                .session
                .tabs
                .into_iter()
                .find(|tab| tab.tab_id == tab_id)
                .ok_or_else(|| {
                    BackendError::failed(
                        "browser_tab_missing",
                        "the browser tab vanished immediately after it was created",
                    )
                })
        })
    }

    fn close_browser_tab(&self, request: MutationRequest<BrowserTabId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .close_tab(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn select_browser_tab(
        &self,
        request: MutationRequest<BrowserTabSelection>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let payload = request.payload;
            runtime
                .browser()
                .service()
                .select_tab(&payload.session_id, &payload.tab_id)
                .await
                .map_err(Into::into)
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
            BrowserCaptureQuality::Standard,
        )
    }

    fn subscribe_browser_frames_with_quality(
        &self,
        tab_id: BrowserTabId,
        next_sequence: u64,
        quality: BrowserCaptureQuality,
    ) -> BackendResult<Box<dyn BrowserFrameSubscription>> {
        Ok(Box::new(NativeBrowserSubscription {
            runtime: self.runtime.clone(),
            tab_id,
            quality,
            next_sequence,
            subscription: None,
            dropped_frames: 0,
        }))
    }

    fn set_browser_viewport(
        &self,
        request: MutationRequest<BrowserViewportRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let payload = request.payload;
            runtime
                .browser()
                .service()
                .set_viewport(
                    &payload.tab_id,
                    payload.width,
                    payload.height,
                    payload.device_scale_factor,
                )
                .await
                .map_err(Into::into)
        })
    }

    fn send_browser_input(
        &self,
        request: MutationRequest<BrowserInputRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let payload = request.payload;
            let input = crate::browser::payload_to_browser_input(&payload.input);
            runtime
                .browser()
                .service()
                .dispatch_input(&payload.tab_id, input)
                .await
                .map_err(Into::into)
        })
    }

    fn resolve_browser_dialog(
        &self,
        request: MutationRequest<BrowserDialogResolution>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let payload = request.payload;
            runtime
                .browser()
                .service()
                .handle_dialog(
                    &payload.tab_id,
                    payload.accept,
                    payload.prompt_text.as_deref(),
                )
                .await
                .map_err(Into::into)
        })
    }

    fn stop_browser_screencast(&self, tab_id: BrowserTabId) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.browser().service().stop_screencast(&tab_id).await;
            Ok(())
        })
    }

    fn navigate_browser_tab(
        &self,
        request: MutationRequest<(BrowserTabId, String)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (tab_id, url) = request.payload;
            runtime
                .browser()
                .service()
                .navigate(&tab_id, &url)
                .await
                .map_err(Into::into)
        })
    }

    fn reload_browser_tab(
        &self,
        request: MutationRequest<(BrowserTabId, bool)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (tab_id, ignore_cache) = request.payload;
            runtime
                .browser()
                .service()
                .reload(&tab_id, ignore_cache)
                .await
                .map_err(Into::into)
        })
    }

    fn go_back_browser_tab(&self, request: MutationRequest<BrowserTabId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .go_back(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn go_forward_browser_tab(
        &self,
        request: MutationRequest<BrowserTabId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .go_forward(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn browser_tab_favicon(
        &self,
        tab_id: BrowserTabId,
    ) -> BackendFuture<'_, Option<vibex_core::BrowserFavicon>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .favicon(&tab_id)
                .await
                .map_err(Into::into)
        })
    }

    fn browser_selection_text(&self, tab_id: BrowserTabId) -> BackendFuture<'_, String> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .selection_text(&tab_id)
                .await
                .map_err(Into::into)
        })
    }

    fn browser_select_menu_at(
        &self,
        tab_id: BrowserTabId,
        x: f64,
        y: f64,
    ) -> BackendFuture<'_, Option<vibex_core::BrowserSelectMenu>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .select_menu_at(&tab_id, x, y)
                .await
                .map_err(Into::into)
        })
    }

    fn choose_browser_select_option(
        &self,
        request: MutationRequest<(BrowserTabId, u32, String)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (tab_id, index, value) = request.payload;
            runtime
                .browser()
                .service()
                .choose_select_option(&tab_id, index, &value)
                .await
                .map_err(Into::into)
        })
    }

    fn browser_element_source_at(
        &self,
        tab_id: BrowserTabId,
        x: f64,
        y: f64,
    ) -> BackendFuture<'_, vibex_core::BrowserElementSource> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .element_source_at(&tab_id, x, y)
                .await
                .map_err(Into::into)
        })
    }

    fn highlight_browser_source(
        &self,
        request: MutationRequest<(BrowserTabId, String, u32)>,
    ) -> BackendFuture<'_, vibex_core::SourceElementMatch> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (tab_id, path, line) = request.payload;
            runtime
                .browser()
                .service()
                .highlight_source(&tab_id, &path, line)
                .await
                .map_err(Into::into)
        })
    }

    fn find_in_browser_page(
        &self,
        tab_id: BrowserTabId,
        query: String,
        forward: bool,
    ) -> BackendFuture<'_, (u32, u32)> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .find_in_page(&tab_id, &query, forward)
                .await
                .map_err(Into::into)
        })
    }

    fn clear_find_in_browser_page(
        &self,
        request: MutationRequest<BrowserTabId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .clear_find_in_page(&request.payload)
                .await;
            Ok(())
        })
    }

    fn browser_cursor_at(&self, tab_id: BrowserTabId, x: f64, y: f64) -> BackendFuture<'_, String> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .cursor_at(&tab_id, x, y)
                .await
                .map_err(Into::into)
        })
    }

    fn set_browser_downloads_enabled(
        &self,
        request: MutationRequest<bool>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .set_downloads_enabled(request.payload)
                .await;
            Ok(())
        })
    }

    fn browser_profile_sources(&self) -> BackendFuture<'_, Vec<vibex_core::BrowserProfileSource>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .browser_profile_sources()
                .await
                .map_err(Into::into)
        })
    }

    fn import_browser_login_state(
        &self,
        request: MutationRequest<vibex_core::BrowserLoginImportRequest>,
    ) -> BackendFuture<'_, vibex_core::BrowserLoginImportReport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .import_browser_login_state(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn clear_browser_data(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::BrowserDataClearReport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .clear_browser_data()
                .await
                .map_err(Into::into)
        })
    }

    fn active_browser_agent_control_sessions(&self) -> BackendFuture<'_, Vec<VibexSessionId>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .browser()
                .service()
                .active_agent_control_sessions()
                .await)
        })
    }

    fn resume_browser_agent_operations(
        &self,
        request: MutationRequest<BrowserSessionId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .browser()
                .service()
                .resume_agent_operations(&request.payload)
                .await;
            Ok(())
        })
    }
}

struct NativePhoneFrameSubscription {
    device_id: String,
    receiver: tokio::sync::broadcast::Receiver<vibex_desktop_runtime::InboundPhoneFrame>,
}

impl crate::PhoneFrameSubscription for NativePhoneFrameSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::PhoneLiveFrame>> {
        Box::pin(async move {
            loop {
                match self.receiver.recv().await {
                    Ok(frame) if frame.device_id.as_str() == self.device_id => {
                        return Ok(Some(vibex_core::PhoneLiveFrame {
                            device_id: self.device_id.clone(),
                            stream_id: frame.stream_id,
                            sequence: frame.sequence,
                            mime_type: "image/jpeg".to_string(),
                            bytes: frame.jpeg,
                            received_at_ms: frame.received_at_ms,
                        }));
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(None),
                }
            }
        })
    }
}

impl crate::PhoneBackend for NativeBackend {
    fn list_phone_devices(&self) -> BackendFuture<'_, Vec<vibex_core::PhoneDeviceInfo>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.phone().device_summaries())
        })
    }

    fn set_phone_device_allowed(
        &self,
        request: MutationRequest<(String, bool)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (device_id, allowed) = request.payload;
            runtime
                .phone()
                .set_device_allowed(&device_id, allowed)
                .map_err(Into::into)
        })
    }

    fn list_phone_active_leases(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::PhoneActiveLeaseSnapshot>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.phone().active_leases())
        })
    }

    fn phone_device_status(
        &self,
        device_id: String,
    ) -> BackendFuture<'_, vibex_core::PhoneStatusSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .phone()
                .device_status(&device_id)
                .await
                .map_err(Into::into)
        })
    }

    fn phone_user_act(
        &self,
        request: MutationRequest<(String, vibex_core::PhoneActionKind, serde_json::Value)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (device_id, action_kind, params) = request.payload;
            let _ = runtime
                .phone()
                .user_act(&device_id, action_kind, params)
                .await?;
            Ok(())
        })
    }

    fn phone_handoff_device(
        &self,
        request: MutationRequest<(String, vibex_core::PhoneHandoffDirection, String)>,
    ) -> BackendFuture<'_, vibex_core::PhoneHandoffResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (device_id, direction, reason) = request.payload;
            runtime
                .phone()
                .handoff_device(&device_id, direction, &reason)
                .await
                .map_err(Into::into)
        })
    }

    fn phone_release_device(
        &self,
        request: MutationRequest<(String, bool)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (device_id, close_display) = request.payload;
            runtime
                .phone()
                .release_device(&device_id, close_display)
                .await
                .map_err(Into::into)
        })
    }

    fn phone_stop_device_control(&self, request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .phone()
                .stop_device_control(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn phone_stream_start(
        &self,
        request: MutationRequest<(String, vibex_core::PhoneStreamStartRequest)>,
    ) -> BackendFuture<'_, vibex_core::PhoneStreamResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (device_id, stream_req) = request.payload;
            runtime
                .phone()
                .stream_start(&device_id, stream_req)
                .await
                .map_err(Into::into)
        })
    }

    fn phone_stream_stop(
        &self,
        request: MutationRequest<String>,
    ) -> BackendFuture<'_, vibex_core::PhoneStreamResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .phone()
                .stream_stop(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn set_phone_relay_live_preview(
        &self,
        request: MutationRequest<bool>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.set_relay_live_preview(request.payload);
            Ok(())
        })
    }

    fn relay_server_allows_phone_live_preview(&self) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.relay_server_allows_live_preview())
        })
    }

    fn subscribe_phone_frames(
        &self,
        device_id: String,
    ) -> BackendResult<Box<dyn crate::PhoneFrameSubscription>> {
        self.runtime.ensure_accepting_actions()?;
        Ok(Box::new(NativePhoneFrameSubscription {
            device_id,
            receiver: self.runtime.phone().subscribe_frames(),
        }))
    }
}

fn map_native_computer_driver_state(
    state: vibex_desktop_runtime::DriverState,
) -> vibex_core::ComputerDriverState {
    match state {
        vibex_desktop_runtime::DriverState::Unknown => vibex_core::ComputerDriverState::Unknown,
        vibex_desktop_runtime::DriverState::Installed {
            path,
            version,
            responsive,
        } => vibex_core::ComputerDriverState::Installed {
            path: path.to_string_lossy().to_string(),
            version,
            responsive,
        },
        vibex_desktop_runtime::DriverState::Missing => vibex_core::ComputerDriverState::Missing,
        vibex_desktop_runtime::DriverState::Installing => {
            vibex_core::ComputerDriverState::Installing
        }
        vibex_desktop_runtime::DriverState::InstallFailed { detail } => {
            vibex_core::ComputerDriverState::InstallFailed { detail }
        }
    }
}

struct NativeComputerFrameSubscription {
    runtime: Arc<DesktopRuntime>,
    session_id: Option<vibex_core::ComputerSessionId>,
    receiver: Option<tokio::sync::watch::Receiver<Option<vibex_core::ComputerFrame>>>,
    initial_sent: bool,
}

impl crate::ComputerFrameSubscription for NativeComputerFrameSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::ComputerFrame>> {
        Box::pin(async move {
            if self.receiver.is_none() {
                let rx = match self.session_id.as_ref() {
                    Some(id) => self.runtime.computer().subscribe_session_frames(id).await,
                    None => {
                        let Some((_, rx)) = self
                            .runtime
                            .computer()
                            .subscribe_frames(None, vibex_core::ComputerToolTier::Visual)
                            .await
                        else {
                            return Ok(None);
                        };
                        rx
                    }
                };
                self.receiver = Some(rx);
            }
            let Some(rx) = self.receiver.as_mut() else {
                return Ok(None);
            };
            if !self.initial_sent {
                self.initial_sent = true;
                let initial = rx.borrow_and_update().clone();
                if let Some(frame) = initial {
                    return Ok(Some(frame));
                }
            }
            loop {
                if rx.changed().await.is_err() {
                    self.receiver = None;
                    return Ok(None);
                }
                let next_frame = rx.borrow_and_update().clone();
                if let Some(frame) = next_frame {
                    return Ok(Some(frame));
                }
            }
        })
    }
}

struct NativeOfficeUpdateSubscription {
    rx: tokio::sync::broadcast::Receiver<vibex_core::OfficeDocumentSnapshot>,
}

impl crate::OfficeUpdateSubscription for NativeOfficeUpdateSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::OfficeDocumentSnapshot>> {
        Box::pin(async move {
            loop {
                match self.rx.recv().await {
                    Ok(snapshot) => return Ok(Some(snapshot)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(None),
                }
            }
        })
    }
}

impl crate::DataBackend for NativeBackend {
    fn open_data_session(
        &self,
        req: vibex_core::OpenDataSessionRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.data().service().open_session_async(req).await?)
        })
    }

    fn read_data_viewport(
        &self,
        req: vibex_core::ReadDataViewportRequest,
    ) -> BackendFuture<'_, vibex_core::DataViewport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.data().service().read_viewport_async(req).await?)
        })
    }

    fn execute_data_sql(
        &self,
        req: vibex_core::ExecuteDataSqlRequest,
    ) -> BackendFuture<'_, vibex_core::DataSqlQueryResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.data().service().execute_sql_async(req).await?)
        })
    }

    fn update_data_cells(
        &self,
        req: vibex_core::UpdateDataCellsRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.data().service().update_cells_async(req).await?)
        })
    }

    fn save_data_document(
        &self,
        req: vibex_core::SaveDataDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::DataDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.data().service().save_document_async(req).await?)
        })
    }

    fn export_data_csv(
        &self,
        req: vibex_core::ExportDataCsvRequest,
    ) -> BackendFuture<'_, vibex_core::DataCsvExport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.data().service().export_csv_async(req).await?)
        })
    }

    fn close_data_session(&self, session_id: vibex_core::DataSessionId) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .data()
                .service()
                .close_session_async(session_id)
                .await;
            Ok(())
        })
    }
}

impl crate::ArchiveBackend for NativeBackend {
    fn open_archive_session(
        &self,
        req: vibex_core::OpenArchiveSessionRequest,
    ) -> BackendFuture<'_, vibex_core::ArchiveDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.archive().service().open_session_async(req).await?)
        })
    }

    fn read_archive_entry(
        &self,
        req: vibex_core::ReadArchiveEntryRequest,
    ) -> BackendFuture<'_, vibex_core::ArchiveEntryPreview> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.archive().service().read_entry_async(req).await?)
        })
    }

    fn extract_archive(
        &self,
        req: vibex_core::ExtractArchiveRequest,
    ) -> BackendFuture<'_, vibex_core::ExtractArchiveResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.archive().service().extract_async(req).await?)
        })
    }

    fn close_archive_session(
        &self,
        session_id: vibex_core::ArchiveSessionId,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .archive()
                .service()
                .close_session_async(session_id)
                .await;
            Ok(())
        })
    }
}

impl crate::MediaBackend for NativeBackend {
    fn open_media_session(
        &self,
        req: vibex_core::OpenMediaSessionRequest,
    ) -> BackendFuture<'_, vibex_core::MediaDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.media().service().open_session_async(req).await?)
        })
    }

    fn read_media_range(
        &self,
        req: vibex_core::ReadMediaRangeRequest,
    ) -> BackendFuture<'_, vibex_core::MediaRangeChunk> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.media().service().read_range_async(req).await?)
        })
    }

    fn close_media_session(&self, session_id: vibex_core::MediaSessionId) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .media()
                .service()
                .close_session_async(session_id)
                .await;
            Ok(())
        })
    }
}

impl crate::PdfBackend for NativeBackend {
    fn open_pdf_session(
        &self,
        req: vibex_core::OpenPdfSessionRequest,
    ) -> BackendFuture<'_, vibex_core::PdfDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.pdf().open_session(req).await?)
        })
    }

    fn render_pdf_page(
        &self,
        req: vibex_core::RenderPdfPageRequest,
    ) -> BackendFuture<'_, vibex_core::PdfRenderedPage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.pdf().render_page(req).await?)
        })
    }

    fn close_pdf_session(&self, session_id: vibex_core::PdfSessionId) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.pdf().close_session(session_id).await?;
            Ok(())
        })
    }
}

impl crate::OfficeBackend for NativeBackend {
    fn open_office_session(
        &self,
        req: vibex_core::OpenOfficeSessionRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.office().service().open_session_async(req).await?)
        })
    }

    fn get_office_session(
        &self,
        session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .get_session_snapshot_async(session_id)
                .await?)
        })
    }

    fn create_office_document(
        &self,
        req: vibex_core::CreateOfficeDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .create_document_async(req)
                .await?)
        })
    }

    fn unlock_office_template(
        &self,
        req: MutationRequest<vibex_core::UnlockOfficeTemplateRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            req.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .unlock_template_async(req.payload)
                .await?)
        })
    }

    fn close_office_session(
        &self,
        session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .close_session_async(session_id)
                .await?)
        })
    }

    fn read_office_outline(
        &self,
        req: vibex_core::ReadOfficeOutlineRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeOutlinePage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.office().service().read_outline_async(req).await?)
        })
    }

    fn read_office_content(
        &self,
        req: vibex_core::OfficeReadContentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeReadContentResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.office().service().read_content_async(req).await?)
        })
    }

    fn read_xlsx_viewport(
        &self,
        req: vibex_core::ReadXlsxViewportRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeSheetViewport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .read_xlsx_viewport_async(req)
                .await?)
        })
    }

    fn render_office_page(
        &self,
        req: vibex_core::RenderOfficePageRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeRenderedImage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.office().service().render_page_async(req).await?)
        })
    }

    fn read_office_metafile(
        &self,
        req: vibex_core::ReadOfficeMetafileRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeMetafilePayload> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.office().service().read_metafile_async(req).await?)
        })
    }

    fn render_office_proposal_diff(
        &self,
        req: vibex_core::RenderOfficeProposalDiffRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeProposalDiffRender> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .render_proposal_diff_async(req)
                .await?)
        })
    }

    fn diff_office_git_file(
        &self,
        req: vibex_core::DiffOfficeGitFileRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeGitDiffSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.office().service().diff_git_file_async(req).await?)
        })
    }

    fn search_office_document(
        &self,
        req: vibex_core::SearchOfficeDocumentRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeSearchPage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .search_document_async(req)
                .await?)
        })
    }

    fn verify_office_session(
        &self,
        session_id: vibex_core::OfficeSessionId,
    ) -> BackendFuture<'_, vibex_core::OfficeVerifyReport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .verify_session_async(session_id)
                .await?)
        })
    }

    fn apply_office_edits(
        &self,
        req: MutationRequest<vibex_core::ApplyOfficeEditsRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeEditOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            req.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .apply_edits_async(req.payload)
                .await?)
        })
    }

    fn propose_office_edits(
        &self,
        req: MutationRequest<vibex_core::ProposeOfficeEditsRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeProposalSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            req.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .propose_edits_async(req.payload)
                .await?)
        })
    }

    fn decide_office_proposal(
        &self,
        req: MutationRequest<vibex_core::DecideOfficeProposalRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            req.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .decide_proposal_async(req.payload)
                .await?)
        })
    }

    fn step_office_history(
        &self,
        req: MutationRequest<vibex_core::StepOfficeHistoryRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeDocumentSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            req.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .step_history_async(req.payload)
                .await?)
        })
    }

    fn save_office_document(
        &self,
        req: MutationRequest<vibex_core::SaveOfficeDocumentRequest>,
    ) -> BackendFuture<'_, vibex_core::OfficeSaveReceipt> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            req.validate()?;
            let mut payload = req.payload;
            if payload.expected_fs_revision.is_none() {
                payload.expected_fs_revision = req.expected_revision;
            }
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .save_document_async(payload)
                .await?)
        })
    }

    fn export_office_artifact(
        &self,
        req: vibex_core::ExportOfficeArtifactRequest,
    ) -> BackendFuture<'_, vibex_core::OfficeExportReceipt> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .office()
                .service()
                .export_artifact_async(req)
                .await?)
        })
    }

    fn subscribe_office_updates(&self) -> BackendResult<Box<dyn crate::OfficeUpdateSubscription>> {
        self.runtime.ensure_accepting_actions()?;
        Ok(Box::new(NativeOfficeUpdateSubscription {
            rx: self.runtime.office().service().subscribe_updates(),
        }))
    }
}

impl crate::ComputerBackend for NativeBackend {
    fn computer_availability(&self) -> BackendFuture<'_, vibex_core::ComputerAvailability> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.computer().availability().await)
        })
    }

    fn computer_driver_state(&self) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(map_native_computer_driver_state(
                runtime.computer().driver_state().await,
            ))
        })
    }

    fn detect_computer_driver(&self) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(map_native_computer_driver_state(
                runtime.computer().detect_driver().await,
            ))
        })
    }

    fn check_computer_driver_update(&self) -> BackendFuture<'_, Option<String>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .computer()
                .check_driver_update(true)
                .await
                .and_then(|info| info.latest_version))
        })
    }

    fn computer_driver_rollback_target(&self) -> BackendFuture<'_, Option<String>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.computer().driver_rollback_target().await)
        })
    }

    fn install_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(map_native_computer_driver_state(
                runtime.computer().install_driver().await,
            ))
        })
    }

    fn upgrade_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(map_native_computer_driver_state(
                runtime.computer().upgrade_driver().await,
            ))
        })
    }

    fn rollback_computer_driver(
        &self,
        _request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::ComputerDriverState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(map_native_computer_driver_state(
                runtime.computer().rollback_driver().await,
            ))
        })
    }

    fn apply_computer_settings(
        &self,
        request: MutationRequest<vibex_core::ComputerRuntimeSettingsWire>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let s = request.payload;
            let converted = vibex_desktop_runtime::ComputerRuntimeSettings {
                enabled: s.enabled,
                approval_policy: s.approval_policy,
                allow_self_target: s.allow_self_target,
                call_timeout_ms: s.call_timeout_ms,
                wayland_opt_in: s.wayland_opt_in,
                virtual_desktop: s.virtual_desktop,
            };
            runtime
                .computer()
                .apply_settings(converted, s.enabled)
                .await
                .map_err(Into::into)
        })
    }

    fn active_computer_session(&self) -> BackendFuture<'_, Option<vibex_core::ComputerSession>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let session_id = runtime
                .computer()
                .service()
                .ensure_session(
                    vibex_desktop_runtime::ComputerSessionKey::Panel,
                    None,
                    vibex_core::ComputerToolTier::Visual,
                )
                .await
                .ok();
            match session_id {
                Some(id) => Ok(runtime.computer().service().session(&id).await),
                None => Ok(None),
            }
        })
    }

    fn computer_session_for_agent(
        &self,
        agent_session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::ComputerSessionId>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .computer()
                .session_for_agent(&agent_session_id)
                .await)
        })
    }

    fn latest_computer_agent_session(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::ComputerSessionId>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.computer().latest_agent_session().await)
        })
    }

    fn active_computer_agent_control_sessions(&self) -> BackendFuture<'_, Vec<VibexSessionId>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .computer()
                .service()
                .active_agent_control_sessions()
                .await)
        })
    }

    fn computer_session_snapshot(
        &self,
        session_id: vibex_core::ComputerSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::ComputerSession>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.computer().service().session(&session_id).await)
        })
    }

    fn computer_ledger(
        &self,
        session_id: vibex_core::ComputerSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::ComputerActionRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.computer().service().ledger(&session_id).await)
        })
    }

    fn stop_computer(&self, request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .computer()
                .stop(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn pause_computer(
        &self,
        request: MutationRequest<(vibex_core::ComputerSessionId, String)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (session_id, reason) = request.payload;
            runtime
                .computer()
                .pause(&session_id, &reason)
                .await
                .map_err(Into::into)
        })
    }

    fn resume_computer(
        &self,
        request: MutationRequest<vibex_core::ComputerSessionId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .computer()
                .resume(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn computer_heartbeat(&self) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.computer().note_heartbeat();
            Ok(())
        })
    }

    fn computer_user_click(
        &self,
        request: MutationRequest<(f64, f64, String, u32)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (x, y, button, click_count) = request.payload;
            runtime
                .computer()
                .user_click(None, x, y, &button, click_count)
                .await
                .map_err(Into::into)
        })
    }

    fn computer_user_scroll(
        &self,
        request: MutationRequest<(f64, f64, f64, f64)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (x, y, delta_x, delta_y) = request.payload;
            runtime
                .computer()
                .user_scroll(None, x, y, delta_x, delta_y)
                .await
                .map_err(Into::into)
        })
    }

    fn computer_user_type_text(&self, request: MutationRequest<String>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .computer()
                .user_type_text(None, request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn computer_user_press_key(
        &self,
        request: MutationRequest<(String, Vec<String>)>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let (key, modifiers) = request.payload;
            runtime
                .computer()
                .user_press_key(None, key, modifiers)
                .await
                .map_err(Into::into)
        })
    }

    fn subscribe_computer_frames(
        &self,
        session_id: Option<vibex_core::ComputerSessionId>,
    ) -> BackendResult<Box<dyn crate::ComputerFrameSubscription>> {
        self.runtime.ensure_accepting_actions()?;
        Ok(Box::new(NativeComputerFrameSubscription {
            runtime: self.runtime.clone(),
            session_id,
            receiver: None,
            initial_sent: false,
        }))
    }
}

impl ManagementBackend for NativeBackend {
    fn list_agents(&self, request: AgentListRequest) -> BackendFuture<'_, AgentListResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_agents(request)
                .map_err(Into::into)
        })
    }

    fn refresh_agent_snapshot(
        &self,
        request: AgentRefreshSnapshotRequest,
    ) -> BackendFuture<'_, AgentRefreshSnapshotResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .refresh_agent_snapshot(request)
                .map_err(Into::into)
        })
    }

    fn install_managed_agent(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .install_managed_agent(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn rollback_managed_agent(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .rollback_managed_agent(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn check_managed_agent_update(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .check_managed_agent_update(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn uninstall_managed_agent(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentManagedInstallState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .uninstall_managed_agent(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn delete_agent_auth_catalog(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent()
                .delete_auth_catalog(&request.payload)
                .map_err(Into::into)
        })
    }

    fn update_agent_config(
        &self,
        request: MutationRequest<AgentUpdateConfigRequest>,
    ) -> BackendFuture<'_, AgentSnapshotEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_agent_config(request.payload)
                .map_err(Into::into)
        })
    }

    fn create_custom_agent(
        &self,
        request: MutationRequest<vibex_core::CustomAgentCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentSnapshotEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_custom_agent(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_custom_agent(
        &self,
        request: MutationRequest<vibex_core::CustomAgentDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_custom_agent(request.payload)
                .map_err(Into::into)
        })
    }

    fn list_profiles(&self) -> BackendFuture<'_, Vec<vibex_core::ProviderProfileSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_profiles()
                .map(|profiles| {
                    profiles
                        .into_iter()
                        .map(|profile| profile.summary())
                        .collect()
                })
                .map_err(Into::into)
        })
    }

    fn agent_model_provider_profile_detail(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderProfileDetailRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_profile(&request.payload.provider_profile_id)?
                .ok_or_else(|| {
                    vibex_core::VibexError::validation(
                        "provider_profile_not_found",
                        "the provider profile was not found",
                    )
                    .into()
                })
        })
    }

    fn select_profile(
        &self,
        request: MutationRequest<ManagementProfileSelectionRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderProfileSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let selection = runtime
                .management()
                .providers()
                .management()
                .set_agent_model_provider_default(vibex_core::AgentModelProviderSetDefaultRequest {
                    scope: request.payload.scope.unwrap_or(
                        vibex_core::ProviderProfileDefaultScope {
                            kind: vibex_core::ProviderDefaultScopeKind::Global,
                            project_id: None,
                            workspace_id: None,
                        },
                    ),
                    agent_id: request.payload.agent_id,
                    provider_profile_id: request.payload.provider_profile_id,
                })
                .map_err(BackendError::from)?;
            let profile_id = selection.provider_profile_id.ok_or_else(|| {
                BackendError::failed(
                    "management_profile_selection_empty",
                    "provider selection returned no active profile",
                )
            })?;
            let profile = runtime
                .management()
                .providers()
                .management()
                .get_profile(&profile_id)
                .map_err(BackendError::from)?
                .ok_or_else(|| {
                    BackendError::failed(
                        "management_profile_missing_after_select",
                        "selected provider profile was not found after the mutation",
                    )
                })?;
            Ok(profile.summary())
        })
    }

    fn list_model_provider_profiles(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ModelProviderProfile>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                // The page lists Providers a reader created. The store also holds
                // the per-kind local defaults, the per-Agent ACP launch configs and
                // the gateway's own Profile; they must exist but are not Suppliers,
                // and drawing them made the page look like it contained entries
                // nobody added.
                .list_visible_model_provider_profiles()
                .map_err(Into::into)
        })
    }

    fn list_model_routes(&self) -> BackendFuture<'_, Vec<vibex_core::ModelRoute>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .service()
                .list_model_routes()
                .map_err(Into::into)
        })
    }

    fn list_all_agent_model_route_bindings(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentModelRouteBinding>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .service()
                .list_all_agent_model_route_bindings()
                .map_err(Into::into)
        })
    }

    fn create_model_route(
        &self,
        request: MutationRequest<vibex_core::ModelRoute>,
    ) -> BackendFuture<'_, vibex_core::ModelRoute> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let route = runtime
                .management()
                .providers()
                .service()
                .create_model_route(request.payload)?;
            // A new group is invisible to a session until the gateway Profile it
            // is selected through lists it, so the catalogue is republished now
            // rather than on the next launch or gateway toggle.
            refresh_gateway_catalog(&runtime)?;
            Ok(route)
        })
    }

    fn update_model_route(
        &self,
        request: MutationRequest<vibex_core::ModelRouteUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelRoute> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let vibex_core::ModelRouteUpdateRequest {
                route,
                expected_revision,
            } = request.payload;
            let route = runtime
                .management()
                .providers()
                .service()
                .update_model_route(route, expected_revision)?;
            // Editing a group's Providers changes which models it offers, and
            // the Profile copy has to follow or a session would offer the old
            // intersection.
            refresh_gateway_catalog(&runtime)?;
            Ok(route)
        })
    }

    fn delete_model_route(
        &self,
        request: MutationRequest<vibex_core::ModelRouteDeleteRequest>,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let deleted = runtime
                .management()
                .providers()
                .service()
                .delete_model_route(&request.payload.model_route_id)?;
            // The Profile must stop offering a route that no longer exists;
            // otherwise the picker lists a model the gateway would refuse.
            refresh_gateway_catalog(&runtime)?;
            Ok(deleted)
        })
    }

    fn bind_agent_model_route(
        &self,
        request: MutationRequest<vibex_core::AgentModelRouteBindRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelRouteBinding> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let vibex_core::AgentModelRouteBindRequest {
                agent_id,
                model_route_id,
                make_default,
            } = request.payload;
            let binding = runtime
                .management()
                .providers()
                .service()
                .bind_model_route(&agent_id, &model_route_id, make_default)?;
            // Binding is what makes a route this Agent's, and the Profile is
            // per Agent: this is the write that puts it in that Agent's picker.
            refresh_gateway_catalog(&runtime)?;
            Ok(binding)
        })
    }

    fn unbind_agent_model_route(
        &self,
        request: MutationRequest<vibex_core::AgentModelRouteUnbindRequest>,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let vibex_core::AgentModelRouteUnbindRequest {
                agent_id,
                model_route_id,
            } = request.payload;
            let removed = runtime
                .management()
                .providers()
                .service()
                .unbind_model_route(&agent_id, &model_route_id)?;
            // The Agent no longer references it, so its Profile must drop the
            // entry too. Leaving it would offer a model the Agent may not use.
            refresh_gateway_catalog(&runtime)?;
            Ok(removed)
        })
    }

    fn set_agent_default_model_route(
        &self,
        request: MutationRequest<vibex_core::AgentModelRouteDefaultRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let vibex_core::AgentModelRouteDefaultRequest {
                agent_id,
                model_route_id,
            } = request.payload;
            runtime
                .management()
                .providers()
                .service()
                .set_agent_default_model_route(&agent_id, &model_route_id)
                .map_err(Into::into)
        })
    }

    fn get_agent_model_source_default(
        &self,
        request: vibex_core::AgentModelSourceDefaultRequest,
    ) -> BackendFuture<'_, vibex_core::AgentModelSourceDefault> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_agent_model_source_default(request)
                .map_err(Into::into)
        })
    }

    fn set_agent_model_source_default(
        &self,
        request: MutationRequest<vibex_core::SetAgentModelSourceDefaultRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelSourceDefault> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .set_agent_model_source_default(request.payload)
                .map_err(Into::into)
        })
    }

    fn clear_agent_model_source_default(
        &self,
        request: MutationRequest<vibex_core::ClearAgentModelSourceDefaultRequest>,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .clear_agent_model_source_default(request.payload)
                .map_err(Into::into)
        })
    }

    fn model_capability_suggestion(
        &self,
        request: ModelCapabilitySuggestionRequest,
    ) -> BackendFuture<'_, Option<GatewayCapabilitySuggestion>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime
                .model_catalog()
                .suggest(
                    &request.provider_id,
                    &request.model_id,
                    vibex_core::unix_timestamp_ms(),
                )
                .map(|suggestion| GatewayCapabilitySuggestion {
                    approximate: suggestion.source.is_approximate(),
                    fields: suggestion
                        .fields()
                        .into_iter()
                        .map(|(field, value)| GatewayCapabilityField {
                            field: field.to_string(),
                            value,
                        })
                        .collect(),
                }))
        })
    }

    fn catalog_offered_models(
        &self,
        request: vibex_core::CatalogOfferedModelsRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::CatalogOfferedModel>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let models = runtime
                .model_catalog()
                .offered_models(&request.provider_id, vibex_core::unix_timestamp_ms());
            let prefix = request
                .only
                .as_deref()
                .map(str::trim)
                .filter(|only| !only.is_empty());
            Ok(models
                .into_iter()
                .filter(|model| prefix.is_none_or(|prefix| model.id.starts_with(prefix)))
                .map(|model| vibex_core::CatalogOfferedModel {
                    id: model.id,
                    display_name: model.display_name,
                    context_tokens: model.context_tokens,
                    output_tokens: model.output_tokens,
                    reasoning: model.reasoning,
                    image_input: model.image_input,
                    pdf_input: model.pdf_input,
                    temperature: model.temperature,
                })
                .collect())
        })
    }

    fn model_canonical_ids(
        &self,
        request: vibex_core::ModelCanonicalIdsRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::ModelCanonicalId>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let state = runtime
                .model_catalog()
                .load(vibex_core::unix_timestamp_ms());
            let catalog = state.catalog();
            Ok(request
                .models
                .into_iter()
                .map(|lookup| vibex_core::ModelCanonicalId {
                    canonical_model_id: catalog.and_then(|catalog| {
                        catalog.canonical_model_id(&lookup.provider_id, &lookup.model_id)
                    }),
                    provider_id: lookup.provider_id,
                    model_id: lookup.model_id,
                })
                .collect())
        })
    }

    fn model_catalog_status(&self) -> BackendFuture<'_, vibex_core::ModelCatalogStatus> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.model_catalog_status())
        })
    }

    fn refresh_model_catalog(&self) -> BackendFuture<'_, vibex_core::ModelCatalogStatus> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.refresh_model_catalog().await.map_err(Into::into)
        })
    }

    fn model_gateway_snapshot(&self) -> BackendFuture<'_, GatewaySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            read_gateway_snapshot(&runtime).map_err(Into::into)
        })
    }

    fn helper_complete(
        &self,
        request: vibex_core::HelperCompletionRequest,
    ) -> BackendFuture<'_, vibex_core::HelperCompletion> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let gateway = runtime.model_gateway();
            let providers = runtime.providers().service();
            vibex_desktop_runtime::helper_ai::complete(&gateway, &providers, request)
                .await
                .map_err(Into::into)
        })
    }

    fn update_model_gateway_settings(
        &self,
        request: MutationRequest<GatewaySettingsUpdateRequest>,
    ) -> BackendFuture<'_, GatewaySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            request.validate()?;
            let payload = request.payload;
            let service = runtime.model_gateway();
            let provider = runtime.providers().service();
            let current = {
                let conn = service.database_pool().open_migrated()?;
                vibex_db::ModelGatewaySettingsRepository::get_or_create(&conn)?
            };
            // A Key command names a Provider and a Key; both have to be real
            // and still named by an enabled group before anything is written,
            // so a typo cannot create a state row for a Key that does not
            // exist. The group list is the gateway's only upstream set.
            let profiles = provider.list_model_provider_profiles()?;
            let route_members = provider.gateway_route_members().unwrap_or_default();
            for update in &payload.account_updates {
                update.validate()?;
                if !route_members.contains(&update.model_provider_profile_id) {
                    return Err(vibex_core::VibexError::validation(
                        "model_gateway_account_upstream_unknown",
                        "the account update names a Provider that no enabled route group uses",
                    )
                    .into());
                }
                let profile = profiles
                    .iter()
                    .find(|profile| profile.id == update.model_provider_profile_id)
                    .ok_or_else(|| {
                        vibex_core::VibexError::validation(
                            "model_gateway_account_provider_unknown",
                            "the account update names a Provider that does not exist",
                        )
                    })?;
                if !profile
                    .credentials
                    .iter()
                    .any(|credential| credential.id == update.credential_id)
                {
                    return Err(vibex_core::VibexError::validation(
                        "model_gateway_account_key_unknown",
                        "the account update names a Key that this Provider does not have",
                    )
                    .into());
                }
            }
            let mut policy = current.policy.clone();
            policy.token_limit = payload.token_limit;
            policy.account_limits = payload.account_limits;
            policy.translate = payload.translate;
            for update in &payload.account_updates {
                match update.preferred {
                    Some(true) => {
                        policy.preferred_keys.insert(
                            update.model_provider_profile_id.clone(),
                            update.credential_id.clone(),
                        );
                    }
                    Some(false)
                        if policy.preferred_keys.get(&update.model_provider_profile_id)
                            == Some(&update.credential_id) =>
                    {
                        policy
                            .preferred_keys
                            .remove(&update.model_provider_profile_id);
                    }
                    // The guard covers clearing this Key's preference; a
                    // different Key's preference is left alone.
                    Some(false) | None => {}
                }
            }
            policy.validate()?;
            let mut next = current.clone();
            next.display_name = payload.display_name;
            next.policy = policy;
            next.revision = payload.expected_revision.saturating_add(1);
            let connection = service.database_pool().open_migrated()?;
            vibex_db::ModelGatewaySettingsRepository::update(
                &connection,
                &next,
                payload.expected_revision,
            )?;
            // Enabled/disabled is per-Key durable state rather than policy, so
            // it is written beside the settings that carried the command.
            let now = vibex_core::unix_timestamp_ms();
            for update in &payload.account_updates {
                if update.enabled.is_some() {
                    vibex_db::ModelProviderAccountStateRepository::apply_update(
                        &connection,
                        update,
                        now,
                    )?;
                }
            }
            service.invalidate_snapshot();
            // A listener that cannot follow the policy is reported through the
            // runtime state, which the Config Center already renders; the write
            // itself still succeeded.
            let _ = service.apply_policy().await;
            match service.base_url() {
                Some(base_url) => {
                    provider.refresh_gateway_profiles(&base_url, &gateway_catalog(&provider)?)?;
                }
                None => {
                    provider.deactivate_gateway_profiles()?;
                }
            }
            read_gateway_snapshot(&runtime).map_err(Into::into)
        })
    }

    fn add_model_provider_credential(
        &self,
        request: MutationRequest<vibex_core::AddModelProviderCredentialRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            request.validate()?;
            let profile = runtime
                .providers()
                .service()
                .add_model_provider_credential(request.payload)?;
            // A Key is part of what a route group's members resolve through, so
            // the catalogue a bound Agent sees is rebuilt here for the same
            // reason an edit rebuilds it.
            refresh_gateway_catalog(&runtime)?;
            Ok(profile)
        })
    }

    fn remove_model_provider_credential(
        &self,
        request: MutationRequest<vibex_core::RemoveModelProviderCredentialRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            request.validate()?;
            let profile = runtime
                .providers()
                .service()
                .remove_model_provider_credential(request.payload)?;
            // A Key is part of what a route group's members resolve through, so
            // the catalogue a bound Agent sees is rebuilt here for the same
            // reason an edit rebuilds it.
            refresh_gateway_catalog(&runtime)?;
            Ok(profile)
        })
    }

    fn set_model_gateway_enabled(&self, enabled: bool) -> BackendFuture<'_, GatewaySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.model_gateway();
            let provider = runtime.providers().service();
            let connection = service.database_pool().open_migrated()?;
            let current = vibex_db::ModelGatewaySettingsRepository::get_or_create(&connection)?;
            let mut next = current.clone();
            next.policy.enabled = enabled;
            next.revision = current.revision.saturating_add(1);
            next.policy.validate()?;
            vibex_db::ModelGatewaySettingsRepository::update(&connection, &next, current.revision)?;
            service.invalidate_snapshot();
            let _ = service.apply_policy().await;
            // An Agent bound to a stopped gateway must be told, and an Agent
            // whose gateway came back must be re-pointed: the address is the
            // same either way, so this only reports what changed.
            match service.base_url() {
                Some(base_url) => {
                    let catalog = provider
                        .gateway_model_catalog()
                        .map(|catalog| {
                            catalog
                                .into_iter()
                                .map(|model| model.display_id())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    provider.refresh_gateway_profiles(&base_url, &catalog)?;
                }
                None => {
                    provider.deactivate_gateway_profiles()?;
                }
            }
            read_gateway_snapshot(&runtime).map_err(Into::into)
        })
    }

    fn set_model_gateway_agent(
        &self,
        _request: MutationRequest<GatewayAgentUpdateRequest>,
    ) -> BackendFuture<'_, GatewaySnapshot> {
        // An Agent reaches the gateway by binding a route group, so there is no
        // per-Agent gateway switch to set. This entry point survives only so an
        // older client gets a refusal it can read instead of an unknown-variant
        // decode failure.
        Box::pin(async {
            Err(vibex_core::VibexError::validation(
                "model_gateway_agent_scope_removed",
                "bind a route group to the Agent instead of switching the gateway per Agent",
            )
            .into())
        })
    }

    fn answer_model_gateway_failover(
        &self,
        prompt_id: vibex_core::RequestId,
        answer: vibex_core::GatewayFailoverAnswer,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            // A `false` here is not a failure: the prompt's window closed while
            // the click was in flight, and the request already took the default.
            Ok(runtime.model_gateway().answer_failover(&prompt_id, answer))
        })
    }

    fn model_gateway_requests(
        &self,
        query: vibex_core::GatewayRequestQuery,
    ) -> BackendFuture<'_, Vec<GatewayRequestSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.model_gateway();
            let logs = service
                .request_history(&query)
                .map_err(vibex_core::VibexError::from)?;
            let profiles = runtime
                .providers()
                .service()
                .list_model_provider_profiles()?;
            Ok(logs
                .into_iter()
                .map(|log| GatewayRequestSummary::from_log(log, &profiles))
                .collect())
        })
    }

    fn model_gateway_inflight(&self) -> BackendFuture<'_, Vec<vibex_core::GatewayInflight>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            // A live read, not a database query: in-flight state exists only
            // while the request does.
            Ok(runtime.model_gateway().inflight_requests())
        })
    }

    fn delete_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::ModelProviderProfileId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_model_provider_profile(&request.payload)?;
            // A deleted Provider's Models leave the catalogue its bound route
            // groups serve, so the hidden per-Agent gateway Profiles have to be
            // rebuilt as well.
            refresh_gateway_catalog(&runtime)?;
            Ok(())
        })
    }

    fn clear_model_gateway_requests(&self) -> BackendFuture<'_, usize> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .model_gateway()
                .clear_requests()
                .map_err(vibex_core::VibexError::from)
                .map_err(Into::into)
        })
    }

    fn create_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::ModelProviderProfileCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_model_provider_profile(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_model_provider_profile(
        &self,
        request: MutationRequest<vibex_core::ModelProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let profile = runtime
                .management()
                .providers()
                .management()
                .update_model_provider_profile(request.payload)
                .map_err(BackendError::from)?;
            // A route group serves the Models of the Providers its members name,
            // so a Provider edit changes what every bound group publishes. The
            // hidden per-Agent gateway Profiles are that published catalogue;
            // without this they keep the list they were built from, and the
            // Agent behind the group never sees the Model the Provider gained.
            refresh_gateway_catalog(&runtime)?;
            Ok(profile)
        })
    }

    fn list_agent_runtime_profiles(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentRuntimeProfile>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_agent_runtime_profiles(&agent_id)
                .map_err(Into::into)
        })
    }

    fn create_agent_runtime_profile(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProfileCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_agent_runtime_profile(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_agent_runtime_profile(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProfileUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_agent_runtime_profile(request.payload)
                .map_err(Into::into)
        })
    }

    fn list_agent_model_provider_bindings(
        &self,
        request: vibex_core::AgentModelProviderBindingListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentModelProviderBinding>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_agent_model_provider_bindings(request)
                .map_err(Into::into)
        })
    }

    fn create_agent_model_provider_binding(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderBindingCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderBinding> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_agent_model_provider_binding(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_agent_model_provider_binding(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderBindingUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentModelProviderBinding> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_agent_model_provider_binding(request.payload)
                .map_err(Into::into)
        })
    }

    fn agent_provider_projection_capability(
        &self,
        request: vibex_core::AgentProviderProjectionCapabilityRequest,
    ) -> BackendFuture<'_, vibex_core::AgentProviderProjectionCapability> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .agent_provider_projection_capability(request)
                .map_err(Into::into)
        })
    }

    fn preview_agent_provider_projection(
        &self,
        request: vibex_core::AgentProviderProjectionPreviewRequest,
    ) -> BackendFuture<'_, vibex_core::AgentProviderProjectionPreview> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .preview_agent_provider_projection(request)
                .map_err(Into::into)
        })
    }

    fn start_agent_runtime_probe(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProbeStartRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProbeRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .start_agent_runtime_probe(request.payload)
                .map_err(Into::into)
        })
    }

    fn get_agent_runtime_probe(
        &self,
        probe_id: vibex_core::AgentRuntimeProbeId,
    ) -> BackendFuture<'_, Option<vibex_core::AgentRuntimeProbeRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_agent_runtime_probe(&probe_id)
                .map_err(Into::into)
        })
    }

    fn list_agent_runtime_probes(
        &self,
        request: vibex_core::AgentRuntimeProbeListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::AgentRuntimeProbeRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_agent_runtime_probes(request)
                .map_err(Into::into)
        })
    }

    fn cancel_agent_runtime_probe(
        &self,
        request: MutationRequest<vibex_core::AgentRuntimeProbeCancelRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentRuntimeProbeRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .cancel_agent_runtime_probe(request.payload)
                .map_err(Into::into)
        })
    }

    fn mutate_provider_credential_secret(
        &self,
        request: MutationRequest<vibex_core::ProviderCredentialSecretMutationRequest>,
    ) -> BackendFuture<'_, vibex_core::ModelProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let profile = runtime
                .management()
                .providers()
                .management()
                .mutate_provider_credential_secret(request.payload)?;
            // A replaced or cleared Key is what a gateway member resolves its
            // upstream authentication from, so the catalogue a bound Agent sees
            // has to be rebuilt with it.
            refresh_gateway_catalog(&runtime)?;
            Ok(profile)
        })
    }

    fn get_model_provider_credential_secret(
        &self,
        request: vibex_core::ModelProviderCredentialSecretRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderCredentialSecretResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_model_provider_credential_secret(request)
                .map_err(Into::into)
        })
    }

    fn health_summaries(&self) -> BackendFuture<'_, Vec<ProviderHealthSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_health_summaries()
                .map_err(Into::into)
        })
    }

    fn run_health_probes(
        &self,
        request: MutationRequest<ProviderRunHealthProbesRequest>,
    ) -> BackendFuture<'_, ProviderRunHealthProbesResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.run_health_probes(request.payload)
            })
            .await
        })
    }

    fn mutate_agent_model_provider_profile_secret(
        &self,
        request: MutationRequest<AgentModelProviderProfileSecretValueUpdateRequest>,
    ) -> BackendFuture<'_, AgentModelProviderProfileSecretValueResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_agent_model_provider_profile_secret_value(request.payload)
                .map_err(Into::into)
        })
    }

    fn get_agent_model_provider_profile_secret_value(
        &self,
        request: AgentModelProviderProfileSecretValueRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileSecretValueResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_agent_model_provider_profile_secret_value(request)
                .map_err(Into::into)
        })
    }

    fn create_agent_model_provider_profile(
        &self,
        request: MutationRequest<AgentModelProviderProfileCreateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_agent_model_provider_profile(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_agent_model_provider_profile(
        &self,
        request: MutationRequest<AgentModelProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_agent_model_provider_profile(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_agent_model_provider_profile(
        &self,
        request: MutationRequest<AgentModelProviderProfileDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_agent_model_provider_profile(request.payload)
                .map_err(Into::into)
        })
    }

    fn bind_agent_model_provider(
        &self,
        request: MutationRequest<vibex_core::AgentModelProviderBindRequest>,
    ) -> BackendFuture<'_, vibex_core::ProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .bind_provider_to_agent(request.payload)
                .map_err(Into::into)
        })
    }

    fn agent_model_provider_display_order(
        &self,
        request: AgentModelProviderDisplayOrderListRequest,
    ) -> BackendFuture<'_, AgentModelProviderDisplayOrderListResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_agent_model_provider_display_order(request)
                .map_err(Into::into)
        })
    }

    fn set_agent_model_provider_display_order(
        &self,
        request: MutationRequest<AgentModelProviderDisplayOrderSetRequest>,
    ) -> BackendFuture<'_, AgentModelProviderDisplayOrderSetResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .set_agent_model_provider_display_order(request.payload)
                .map_err(Into::into)
        })
    }

    fn test_agent_model_provider_profile(
        &self,
        request: AgentModelProviderProfileTestRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileTestResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.test_agent_model_provider_profile(request)
            })
            .await
        })
    }

    fn fetch_agent_model_provider_profile_models(
        &self,
        request: AgentModelProviderProfileFetchModelsRequest,
    ) -> BackendFuture<'_, AgentModelProviderProfileFetchModelsResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.fetch_agent_model_provider_profile_models(request)
            })
            .await
        })
    }

    fn test_model_provider_credential(
        &self,
        request: vibex_core::ModelProviderKeyTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.test_model_provider_credential(request)
            })
            .await
        })
    }

    fn test_model_provider_proxy(
        &self,
        request: vibex_core::ModelProviderProxyTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.test_model_provider_proxy(request)
            })
            .await
        })
    }

    fn probe_model_provider_endpoints(
        &self,
        request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderEndpointProbeResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.probe_model_provider_endpoints(request)
            })
            .await
        })
    }

    fn fetch_model_provider_profile_models(
        &self,
        request: vibex_core::ModelProviderFetchModelsRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderFetchModelsResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.fetch_model_provider_profile_models(request)
            })
            .await
        })
    }

    fn test_model_provider_profile(
        &self,
        request: vibex_core::ModelProviderTestRequest,
    ) -> BackendFuture<'_, vibex_core::ModelProviderTestResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.test_model_provider_profile(request)
            })
            .await
        })
    }

    fn fetch_agent_model_provider_draft_models(
        &self,
        request: AgentModelProviderDraftFetchModelsRequest,
    ) -> BackendFuture<'_, AgentModelProviderDraftFetchModelsResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            run_provider_blocking(&runtime, move |service| {
                service.fetch_agent_model_provider_draft_models(request)
            })
            .await
        })
    }

    fn capability_summaries(&self) -> BackendFuture<'_, Vec<ProviderCapabilitySummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_capability_summaries()
                .map_err(Into::into)
        })
    }

    fn run_capability_probes(
        &self,
        request: MutationRequest<ProviderRunCapabilityProbesRequest>,
    ) -> BackendFuture<'_, ProviderRunCapabilityProbesResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .run_capability_probes(request.payload)
                .map_err(Into::into)
        })
    }

    fn mcp_servers(&self) -> BackendFuture<'_, Vec<McpServer>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_mcp_servers()
                .map_err(Into::into)
        })
    }

    fn create_mcp_server(
        &self,
        request: MutationRequest<McpServerCreateRequest>,
    ) -> BackendFuture<'_, McpServer> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_mcp_server(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_mcp_server(
        &self,
        request: MutationRequest<McpServerUpdateRequest>,
    ) -> BackendFuture<'_, McpServer> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_mcp_server(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_mcp_server(
        &self,
        request: MutationRequest<McpServerDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_mcp_server(request.payload)
                .map_err(Into::into)
        })
    }

    fn set_mcp_server_agent_matrix(
        &self,
        request: MutationRequest<McpServerSetAgentMatrixRequest>,
    ) -> BackendFuture<'_, McpServer> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .set_mcp_server_agent_matrix(request.payload)
                .map_err(Into::into)
        })
    }

    fn mcp_server_agent_matrix(
        &self,
        request: McpServerAgentMatrixListRequest,
    ) -> BackendFuture<'_, Vec<McpServerAgentMatrix>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_mcp_server_agent_matrix(request)
                .map_err(Into::into)
        })
    }

    fn discover_mcp_sources(
        &self,
        request: McpServerDiscoverRequest,
    ) -> BackendFuture<'_, McpServerDiscoveryResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .discover_mcp_sources(request)
                .map_err(Into::into)
        })
    }

    fn import_mcp_servers(
        &self,
        request: MutationRequest<McpServerImportRequest>,
    ) -> BackendFuture<'_, McpServerImportResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .import_mcp_servers(request.payload)
                .map_err(Into::into)
        })
    }

    fn validate_mcp_server(
        &self,
        request: McpServerValidateRequest,
    ) -> BackendFuture<'_, McpServerValidationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .validate_mcp_server(request)
                .map_err(Into::into)
        })
    }

    fn search_mcp_market(
        &self,
        request: McpMarketSearchRequest,
    ) -> BackendFuture<'_, McpMarketSearchResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            // A catalog fetch is blocking I/O; running it on the async worker
            // would stall every other task sharing the thread.
            tokio::task::spawn_blocking(move || service.search_mcp_market(request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_search_task_failed",
                        "the market search task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn mcp_market_icon(&self, entry_id: String) -> BackendFuture<'_, McpMarketIcon> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.mcp_market_icon(&entry_id))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_icon_task_failed",
                        "the market icon task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn install_mcp_market_entry(
        &self,
        request: MutationRequest<McpMarketInstallRequest>,
    ) -> BackendFuture<'_, McpMarketInstallResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.install_mcp_market_entry(request.payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_install_task_failed",
                        "the market install task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn skills(&self) -> BackendFuture<'_, Vec<Skill>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_skills()
                .map_err(Into::into)
        })
    }

    fn create_skill(
        &self,
        request: MutationRequest<SkillCreateRequest>,
    ) -> BackendFuture<'_, Skill> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_skill(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_skill(
        &self,
        request: MutationRequest<SkillUpdateRequest>,
    ) -> BackendFuture<'_, Skill> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_skill(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_skill(&self, request: MutationRequest<SkillDeleteRequest>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_skill(request.payload)
                .map_err(Into::into)
        })
    }

    fn set_skill_agent_matrix(
        &self,
        request: MutationRequest<SkillSetAgentMatrixRequest>,
    ) -> BackendFuture<'_, Skill> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .set_skill_agent_matrix(request.payload)
                .map_err(Into::into)
        })
    }

    fn skill_agent_matrix(
        &self,
        request: SkillAgentMatrixListRequest,
    ) -> BackendFuture<'_, Vec<SkillAgentMatrix>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_skill_agent_matrix(request)
                .map_err(Into::into)
        })
    }

    fn discover_skill_sources(
        &self,
        request: SkillDiscoverRequest,
    ) -> BackendFuture<'_, SkillDiscoveryResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .discover_skill_sources(request)
                .map_err(Into::into)
        })
    }

    fn import_skills(
        &self,
        request: MutationRequest<SkillImportRequest>,
    ) -> BackendFuture<'_, SkillImportResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .import_skills(request.payload)
                .map_err(Into::into)
        })
    }

    fn validate_skill(
        &self,
        request: SkillValidateRequest,
    ) -> BackendFuture<'_, SkillValidationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .validate_skill(request)
                .map_err(Into::into)
        })
    }

    fn search_skill_market(
        &self,
        request: SkillMarketSearchRequest,
    ) -> BackendFuture<'_, SkillMarketSearchResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.search_skill_market(request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_search_task_failed",
                        "the market search task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn market_asset(&self, icon_url: String) -> BackendFuture<'_, MarketIcon> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.market_asset(&icon_url))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_asset_task_failed",
                        "the market picture task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn skill_market_summaries(
        &self,
        request: SkillMarketSummaryRequest,
    ) -> BackendFuture<'_, SkillMarketSummaryResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.skill_market_summaries(request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_summary_task_failed",
                        "the market summary task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn skill_market_document(
        &self,
        request: SkillMarketDocumentRequest,
    ) -> BackendFuture<'_, SkillMarketDocument> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.skill_market_document(request))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_document_task_failed",
                        "the market document task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn install_skill_market_entry(
        &self,
        request: MutationRequest<SkillMarketInstallRequest>,
    ) -> BackendFuture<'_, SkillMarketInstallResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let service = runtime.management().providers().management();
            tokio::task::spawn_blocking(move || service.install_skill_market_entry(request.payload))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "market_install_task_failed",
                        "the market install task did not complete",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn prompts(&self) -> BackendFuture<'_, Vec<Prompt>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_prompts()
                .map_err(Into::into)
        })
    }

    fn create_prompt(
        &self,
        request: MutationRequest<PromptCreateRequest>,
    ) -> BackendFuture<'_, Prompt> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_prompt(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_prompt(
        &self,
        request: MutationRequest<PromptUpdateRequest>,
    ) -> BackendFuture<'_, Prompt> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_prompt(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_prompt(
        &self,
        request: MutationRequest<PromptDeleteRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_prompt(request.payload)
                .map_err(Into::into)
        })
    }

    fn validate_prompt(
        &self,
        request: PromptValidateRequest,
    ) -> BackendFuture<'_, PromptValidationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .validate_prompt(request)
                .map_err(Into::into)
        })
    }

    fn record_prompt_usage(
        &self,
        request: MutationRequest<PromptUsageRecordRequest>,
    ) -> BackendFuture<'_, PromptUsage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .record_prompt_usage(request.payload)
                .map_err(Into::into)
        })
    }

    fn hooks(&self) -> BackendFuture<'_, Vec<Hook>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_hooks()
                .map_err(Into::into)
        })
    }

    fn create_hook(&self, request: MutationRequest<HookCreateRequest>) -> BackendFuture<'_, Hook> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_hook(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_hook(&self, request: MutationRequest<HookUpdateRequest>) -> BackendFuture<'_, Hook> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_hook(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_hook(&self, request: MutationRequest<HookDeleteRequest>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .delete_hook(request.payload)
                .map_err(Into::into)
        })
    }

    fn preview_hook_install(
        &self,
        request: HookInstallPreviewRequest,
    ) -> BackendFuture<'_, HookInstallPreview> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .preview_hook_install(request)
                .map_err(Into::into)
        })
    }

    fn scheduled_tasks(
        &self,
        request: ScheduledTaskListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::ScheduledTask>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .list(request)
                .map_err(Into::into)
        })
    }

    fn create_scheduled_task(
        &self,
        request: MutationRequest<ScheduledTaskCreateRequest>,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .create(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_scheduled_task(
        &self,
        request: MutationRequest<ScheduledTaskUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .update(request.payload)
                .map_err(Into::into)
        })
    }

    fn set_scheduled_task_status(
        &self,
        task_id: ScheduledTaskId,
        paused: bool,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            if paused {
                runtime.management().scheduled().pause(&task_id)
            } else {
                runtime.management().scheduled().resume(&task_id)
            }
            .map_err(Into::into)
        })
    }

    fn delete_scheduled_task(&self, task_id: ScheduledTaskId) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .delete(&task_id)
                .map(|_| ())
                .map_err(Into::into)
        })
    }

    fn scheduled_task_runs(
        &self,
        request: ScheduledTaskRunListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskRun>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .list_runs(request)
                .map_err(Into::into)
        })
    }

    fn scheduled_task_attention(
        &self,
        request: ScheduledTaskAttentionListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskAttentionSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .list_attention(request)
                .map_err(Into::into)
        })
    }

    fn scheduled_task_audit(
        &self,
        request: ScheduledTaskAuditListRequest,
    ) -> BackendFuture<'_, Vec<ScheduledTaskAuditRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .list_audit(request)
                .map_err(Into::into)
        })
    }

    fn claim_due_scheduled_task(
        &self,
        task_id: ScheduledTaskId,
        now_ms: i64,
    ) -> BackendFuture<'_, Option<ScheduledTaskRun>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .scheduled()
                .claim_due(&task_id, now_ms)
                .map_err(Into::into)
        })
    }

    fn automation_graphs(
        &self,
        request: AutomationGraphListRequest,
    ) -> BackendFuture<'_, Vec<AutomationGraph>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .list(request)
                .map_err(Into::into)
        })
    }

    fn create_automation_graph(
        &self,
        request: MutationRequest<AutomationGraphCreateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .create(request.payload)
                .map_err(Into::into)
        })
    }

    fn update_automation_graph(
        &self,
        request: MutationRequest<AutomationGraphUpdateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .update(request.payload)
                .map_err(Into::into)
        })
    }

    fn replace_automation_definition(
        &self,
        request: MutationRequest<AutomationGraphDefinitionUpdateRequest>,
    ) -> BackendFuture<'_, AutomationGraph> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .replace_definition(request.payload)
                .map_err(Into::into)
        })
    }

    fn set_automation_graph_status(
        &self,
        graph_id: AutomationGraphId,
        status: AutomationGraphStatus,
    ) -> BackendFuture<'_, AutomationGraph> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let handle = runtime.management().automation();
            if status == vibex_core::AutomationGraphStatus::Paused {
                handle.pause(&graph_id)
            } else {
                handle.resume(&graph_id)
            }
            .map_err(Into::into)
        })
    }

    fn archive_automation_graph(
        &self,
        graph_id: AutomationGraphId,
    ) -> BackendFuture<'_, AutomationGraph> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .archive(&graph_id)
                .map_err(Into::into)
        })
    }

    fn automation_runs(
        &self,
        request: AutomationRunListRequest,
    ) -> BackendFuture<'_, Vec<AutomationRun>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .list_runs(request)
                .map_err(Into::into)
        })
    }

    fn automation_run_steps(
        &self,
        request: AutomationRunStepListRequest,
    ) -> BackendFuture<'_, Vec<AutomationRunStep>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .list_steps(request)
                .map_err(Into::into)
        })
    }

    fn start_automation_run(
        &self,
        request: MutationRequest<AutomationRunStartRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .start_run(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn resume_automation_run(
        &self,
        request: MutationRequest<AutomationRunResumeRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .resume_run(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_automation_run(
        &self,
        request: MutationRequest<AutomationRunCancelRequest>,
    ) -> BackendFuture<'_, AutomationRun> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .automation()
                .cancel_run(request.payload)
                .map_err(Into::into)
        })
    }

    fn refresh_detected_agent_versions(&self) -> BackendFuture<'_, usize> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .refresh_detected_agent_versions()
                .map_err(Into::into)
        })
    }

    fn agent_catalog(&self) -> BackendFuture<'_, AgentCatalogListResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_agent_catalog()
                .map_err(Into::into)
        })
    }

    fn acp_catalog_presets(&self) -> BackendFuture<'_, AcpProviderCatalogListResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_acp_catalog_presets()
                .map_err(Into::into)
        })
    }

    fn acp_profile_config(
        &self,
        provider_profile_id: ProviderProfileId,
    ) -> BackendFuture<'_, AcpProviderConfig> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .get_acp_profile_config_for_launch(provider_profile_id)
                .map_err(Into::into)
        })
    }

    fn update_acp_profile_config(
        &self,
        request: MutationRequest<AcpProviderProfileUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .update_acp_profile_config(request.payload)
                .map_err(Into::into)
        })
    }

    fn preview_native_import(
        &self,
        request: ProviderNativeImportPreviewRequest,
    ) -> BackendFuture<'_, ProviderNativeImportPreview> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .preview_native_import(request)
                .map_err(Into::into)
        })
    }

    fn create_profile_from_import(
        &self,
        request: MutationRequest<ProviderNativeImportCreateRequest>,
    ) -> BackendFuture<'_, ProviderNativeImportCreateResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .create_profile_from_import(request.payload)
                .map_err(Into::into)
        })
    }

    fn preview_native_export(
        &self,
        request: ProviderNativeExportPreviewRequest,
    ) -> BackendFuture<'_, ProviderNativeExportPreview> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .preview_native_export(request)
                .map_err(Into::into)
        })
    }

    fn apply_native_export(
        &self,
        request: MutationRequest<ProviderNativeExportApplyRequest>,
    ) -> BackendFuture<'_, ProviderNativeExportApplyResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .apply_native_export(request.payload)
                .map_err(Into::into)
        })
    }

    fn rollback_native_export(
        &self,
        request: MutationRequest<ProviderNativeExportRollbackRequest>,
    ) -> BackendFuture<'_, ProviderNativeExportRollbackResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .rollback_native_export(request.payload)
                .map_err(Into::into)
        })
    }

    fn native_exports(
        &self,
        request: ProviderNativeExportListRequest,
    ) -> BackendFuture<'_, Vec<ProviderNativeExportRecordSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_native_exports(request)
                .map_err(Into::into)
        })
    }

    fn usage_summaries(
        &self,
        request: ProviderUsageListRequest,
    ) -> BackendFuture<'_, Vec<ProviderUsageSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .providers()
                .management()
                .list_usage_summaries(request)
                .map_err(Into::into)
        })
    }

    fn management_snapshot(
        &self,
        request: ManagementSnapshotPayload,
    ) -> BackendFuture<'_, RemoteProviderManagementSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            vibex_desktop_runtime::assemble_management_snapshot(
                &runtime.management(),
                request.default_scope,
                request.refresh_agent_versions,
            )
            .await
            .map_err(Into::into)
        })
    }

    fn export_diagnostics(
        &self,
        request: MutationRequest<DiagnosticExportPayload>,
    ) -> BackendFuture<'_, DiagnosticExportOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime.management().export_diagnostics(request.payload)?)
        })
    }

    fn backup_create(
        &self,
        request: MutationRequest<BackupCreatePayload>,
    ) -> BackendFuture<'_, BackupCreateOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime.management().backup_create(request.payload)?)
        })
    }

    fn backup_inspect(
        &self,
        request: BackupInspectPayload,
    ) -> BackendFuture<'_, BackupInspectOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.management().backup_inspect(request)?)
        })
    }

    fn backup_restore(
        &self,
        request: MutationRequest<BackupRestorePayload>,
    ) -> BackendFuture<'_, BackupRestoreOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime.management().backup_restore(request.payload)?)
        })
    }

    fn rc_import(
        &self,
        request: MutationRequest<RcImportPayload>,
    ) -> BackendFuture<'_, RcImportOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime.management().rc_import(request.payload)?)
        })
    }

    fn relay_status(&self) -> BackendFuture<'_, RelayStatusSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let status = runtime.management().relay().get_status().await;
            Ok(RelayStatusSummary {
                state: map_relay_state(status.state),
                room_id: status.room_id,
                pc_peer_id: status.pc_peer_id,
                pc_public_key: status.pc_public_key,
                reconnect_attempt: status.reconnect_attempt,
                next_retry_at_ms: status.next_retry_at_ms,
                last_error: status.last_error,
            })
        })
    }

    fn list_im_channels(&self) -> BackendFuture<'_, Vec<ImChannelSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .list_channels()
                .await
                .map_err(Into::into)
        })
    }

    fn create_im_channel(
        &self,
        request: MutationRequest<ImChannelDraft>,
    ) -> BackendFuture<'_, ImChannelSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .create_channel(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn set_im_channel_enabled(
        &self,
        request: MutationRequest<ImChannelEnabledRequest>,
    ) -> BackendFuture<'_, ImChannelSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .set_channel_enabled(&request.payload.channel_id, request.payload.enabled)
                .await
                .map_err(Into::into)
        })
    }

    fn set_im_channel_bot_token(
        &self,
        request: MutationRequest<ImChannelSecretUpdateRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .set_bot_token(&request.payload.channel_id, &request.payload.bot_token)
                .await
                .map_err(Into::into)
        })
    }

    fn set_im_channel_app_secret(
        &self,
        request: MutationRequest<ImChannelAppSecretUpdateRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .set_app_secret(&request.payload.channel_id, &request.payload.app_secret)
                .await
                .map_err(Into::into)
        })
    }

    fn delete_im_channel(&self, request: MutationRequest<ImChannelId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .delete_channel(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn set_im_channel_default_session(
        &self,
        request: MutationRequest<ImChannelDefaultSessionUpdate>,
    ) -> BackendFuture<'_, ImChannelSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .set_default_session(&request.payload.channel_id, request.payload.default_session)
                .await
                .map_err(Into::into)
        })
    }

    fn set_im_channel_event_filter(
        &self,
        request: MutationRequest<ImChannelEventFilterUpdate>,
    ) -> BackendFuture<'_, ImChannelSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .set_event_filter(&request.payload.channel_id, request.payload.event_filter)
                .await
                .map_err(Into::into)
        })
    }

    fn set_im_channel_locale(
        &self,
        request: MutationRequest<ImChannelLocaleUpdate>,
    ) -> BackendFuture<'_, ImChannelSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .set_channel_locale(&request.payload.channel_id, request.payload.locale)
                .await
                .map_err(Into::into)
        })
    }

    fn test_im_channel(&self, channel_id: ImChannelId) -> BackendFuture<'_, ImChannelTestReport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .test_channel(&channel_id)
                .await
                .map_err(Into::into)
        })
    }

    fn create_im_pairing_code(
        &self,
        request: MutationRequest<ImPairingRequest>,
    ) -> BackendFuture<'_, ImPairingCodeInfo> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .create_pairing_code(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn list_im_principals(
        &self,
        channel_id: ImChannelId,
    ) -> BackendFuture<'_, Vec<ImPrincipalSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .list_principals(&channel_id)
                .await
                .map_err(Into::into)
        })
    }

    fn revoke_im_principal(
        &self,
        request: MutationRequest<ImPrincipalId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .revoke_principal(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn list_im_bindings(
        &self,
        channel_id: ImChannelId,
    ) -> BackendFuture<'_, Vec<ImBindingSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .list_bindings(&channel_id)
                .await
                .map_err(Into::into)
        })
    }

    fn revoke_im_binding(&self, request: MutationRequest<ImBindingId>) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .im_channels()
                .revoke_binding(&request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn operator_status(&self) -> BackendFuture<'_, vibex_core::OperatorStatusSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.management().operator().status().map_err(Into::into)
        })
    }

    fn update_operator_config(
        &self,
        request: MutationRequest<vibex_core::OperatorConfig>,
    ) -> BackendFuture<'_, vibex_core::OperatorStatusSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .update_config(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn list_operator_principals(&self) -> BackendFuture<'_, Vec<vibex_core::OperatorPrincipal>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .list_principals()
                .map_err(Into::into)
        })
    }

    fn issue_operator_token(
        &self,
        request: MutationRequest<vibex_core::OperatorIssueTokenRequest>,
    ) -> BackendFuture<'_, vibex_core::OperatorIssuedToken> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .issue_token(&request.payload)
                .map_err(Into::into)
        })
    }

    fn rotate_operator_token(
        &self,
        request: MutationRequest<vibex_core::OperatorRotateTokenRequest>,
    ) -> BackendFuture<'_, vibex_core::OperatorIssuedToken> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .rotate_token(&request.payload)
                .map_err(Into::into)
        })
    }

    fn update_operator_principal(
        &self,
        request: MutationRequest<vibex_core::OperatorUpdatePrincipalRequest>,
    ) -> BackendFuture<'_, vibex_core::OperatorPrincipal> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .update_principal(&request.payload)
                .map_err(Into::into)
        })
    }

    fn revoke_operator_principal(
        &self,
        request: MutationRequest<vibex_core::OperatorPrincipalId>,
    ) -> BackendFuture<'_, vibex_core::OperatorPrincipal> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .revoke_principal(&request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_operator_principal(
        &self,
        request: MutationRequest<vibex_core::OperatorPrincipalId>,
    ) -> BackendFuture<'_, vibex_core::OperatorPrincipal> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .delete_principal(&request.payload)
                .map_err(Into::into)
        })
    }

    fn reveal_operator_token_secret(
        &self,
        principal_id: vibex_core::OperatorPrincipalId,
    ) -> BackendFuture<'_, vibex_core::OperatorTokenSecret> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .reveal_token_secret(&principal_id)
                .map_err(Into::into)
        })
    }

    fn list_operator_audit(
        &self,
        request: vibex_core::OperatorAuditListRequest,
    ) -> BackendFuture<'_, Vec<vibex_core::OperatorAuditRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .operator()
                .list_audit(&request)
                .map_err(Into::into)
        })
    }

    fn list_compute_workers(
        &self,
        refresh_statuses: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::ComputeWorkerSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let compute = runtime.compute();
            if refresh_statuses {
                compute.refresh_worker_statuses().await.map_err(Into::into)
            } else {
                tokio::task::spawn_blocking(move || compute.list_workers())
                    .await
                    .map_err(|_| {
                        BackendError::failed(
                            "compute_workers_task_failed",
                            "listing compute workers was interrupted",
                        )
                    })?
                    .map_err(Into::into)
            }
        })
    }

    fn list_compute_jobs(
        &self,
        limit: usize,
    ) -> BackendFuture<'_, Vec<vibex_core::ComputeJobSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .compute()
                .list_jobs(limit.clamp(1, 200))
                .await
                .map_err(Into::into)
        })
    }

    fn set_compute_worker_enabled(
        &self,
        request: MutationRequest<crate::ComputeWorkerEnabledRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let compute = runtime.compute();
            let device_id = request.payload.device_id;
            let enabled = request.payload.enabled;
            tokio::task::spawn_blocking(move || compute.set_worker_enabled(&device_id, enabled))
                .await
                .map_err(|_| {
                    BackendError::failed(
                        "compute_worker_toggle_interrupted",
                        "updating the compute worker was interrupted",
                    )
                })?
                .map_err(Into::into)
        })
    }

    fn cancel_compute_job(
        &self,
        request: MutationRequest<crate::ComputeJobCancelRequest>,
    ) -> BackendFuture<'_, vibex_core::ComputeJobSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .compute()
                .cancel(
                    &request.payload.job_id,
                    &request.payload.reason,
                    Duration::from_secs(65),
                )
                .await
                .map_err(Into::into)
        })
    }

    fn create_compute_worker_pairing_code(
        &self,
        request: MutationRequest<Option<u32>>,
    ) -> BackendFuture<'_, vibex_core::ComputeWorkerPairingCodeResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let remote = runtime.remote();
            let ttl_ms = request.payload;
            let pairing = tokio::task::spawn_blocking(move || {
                remote.create_compute_worker_pairing_code(ttl_ms)
            })
            .await
            .map_err(|_| {
                BackendError::failed(
                    "compute_pairing_interrupted",
                    "minting the compute worker pairing code was interrupted",
                )
            })??;
            let snapshot = runtime.remote_connectivity().snapshot().await;
            let pair_command_origin = [
                vibex_desktop_runtime::RemoteConnectivityMethod::TailscaleServe,
                vibex_desktop_runtime::RemoteConnectivityMethod::Direct,
            ]
            .into_iter()
            .filter_map(|method| snapshot.method(method))
            .find(|method| method.state == vibex_desktop_runtime::RemoteMethodState::Online)
            .and_then(|method| method.origin.clone());
            Ok(vibex_core::ComputeWorkerPairingCodeResponse {
                pairing,
                pair_command_origin,
            })
        })
    }

    fn storage_usage(&self) -> BackendFuture<'_, vibex_core::StorageUsage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let home_dir = runtime.config().home_dir.clone();
            tokio::task::spawn_blocking(move || {
                vibex_desktop_runtime::storage::storage_usage(&home_dir)
            })
            .await
            .map_err(|_| {
                BackendError::failed(
                    "desktop_storage_usage_interrupted",
                    "runtime storage inspection was interrupted",
                )
            })?
            .map_err(Into::into)
        })
    }

    fn clear_storage(
        &self,
        request: MutationRequest<vibex_core::StorageCleanupKind>,
    ) -> BackendFuture<'_, vibex_core::StorageCleanupReport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .clear_storage(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn get_network_proxy(&self) -> BackendFuture<'_, vibex_core::RuntimeNetworkProxyConfig> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(vibex_desktop_runtime::network_proxy::to_wire(
                &vibex_desktop_runtime::network_proxy::current_settings(),
            ))
        })
    }

    fn set_network_proxy(
        &self,
        request: MutationRequest<vibex_core::RuntimeNetworkProxyConfig>,
    ) -> BackendFuture<'_, vibex_core::RuntimeNetworkProxyConfig> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let home_dir = runtime.config().home_dir.clone();
            let settings = vibex_desktop_runtime::network_proxy::from_wire(&request.payload);
            let applied = tokio::task::spawn_blocking(move || {
                vibex_desktop_runtime::network_proxy::configure_persisted(&home_dir, &settings)
            })
            .await
            .map_err(|_| {
                BackendError::failed(
                    "network_proxy_interrupted",
                    "updating runtime network proxy was interrupted",
                )
            })?
            .map_err(|message| {
                BackendError::from(vibex_core::VibexError::validation(
                    "network_proxy_invalid",
                    message,
                ))
            })?;
            Ok(vibex_desktop_runtime::network_proxy::to_wire(&applied))
        })
    }

    fn test_network_proxy(
        &self,
        config: vibex_core::RuntimeNetworkProxyConfig,
    ) -> BackendFuture<'_, vibex_core::RuntimeNetworkProxyTestResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let settings = vibex_desktop_runtime::network_proxy::from_wire(&config);
            let elapsed = vibex_desktop_runtime::network_proxy::test_connection(&settings)
                .await
                .map_err(|message| BackendError::failed("network_proxy_test_failed", message))?;
            let latency_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            Ok(vibex_core::RuntimeNetworkProxyTestResult { latency_ms })
        })
    }

    fn agent_update_snapshot(&self) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.agent_updates().snapshot())
        })
    }

    fn agent_update_settings(&self) -> BackendFuture<'_, vibex_core::AgentUpdateSettings> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.agent_updates().settings())
        })
    }

    fn set_agent_update_settings(
        &self,
        request: MutationRequest<vibex_core::AgentUpdateSettings>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSettings> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let monitor = runtime.agent_updates();
            monitor.set_settings(request.payload);
            Ok(monitor.settings())
        })
    }

    fn check_all_agent_updates(
        &self,
        reason: vibex_core::AgentUpdateCheckReason,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .agent_updates()
                .check_all(reason)
                .await
                .map_err(Into::into)
        })
    }

    fn update_all_agents(
        &self,
        request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent_updates()
                .update_all()
                .await
                .map_err(Into::into)
        })
    }

    fn update_agent(
        &self,
        request: MutationRequest<vibex_core::AgentId>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent_updates()
                .update_agent(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn rollback_agent(
        &self,
        request: MutationRequest<vibex_core::AgentId>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .agent_updates()
                .rollback_agent(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn skip_agent_version(
        &self,
        request: MutationRequest<(vibex_core::AgentId, String)>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let (agent_id, version) = request.payload;
            Ok(runtime.agent_updates().skip_version(&agent_id, version))
        })
    }

    fn cancel_pending_agent_update(
        &self,
        request: MutationRequest<vibex_core::AgentId>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            Ok(runtime.agent_updates().cancel_pending(&request.payload))
        })
    }

    fn dismiss_completed_agent_updates(
        &self,
        request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::AgentUpdateSummarySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let monitor = runtime.agent_updates();
            monitor.dismiss_completed();
            Ok(monitor.snapshot())
        })
    }
}

fn map_relay_state(state: RelayClientConnectionState) -> RelayConnectionState {
    match state {
        RelayClientConnectionState::Disabled => RelayConnectionState::Disabled,
        RelayClientConnectionState::Disconnected => RelayConnectionState::Disconnected,
        RelayClientConnectionState::Connecting => RelayConnectionState::Connecting,
        RelayClientConnectionState::Connected => RelayConnectionState::Connected,
        RelayClientConnectionState::Retrying => RelayConnectionState::Retrying,
        RelayClientConnectionState::Degraded => RelayConnectionState::Degraded,
        RelayClientConnectionState::Error => RelayConnectionState::Error,
    }
}

impl DeviceBackend for NativeBackend {
    fn create_pairing_offer(
        &self,
        request: MutationRequest<RemoteCreatePairingCodeRequest>,
    ) -> BackendFuture<'_, RemoteCreatePairingCodeResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .create_pairing_code(request.payload)
                .map_err(Into::into)
        })
    }

    fn create_pairing_offer_v2(
        &self,
        request: MutationRequest<RemoteCreatePairingOfferRequest>,
    ) -> BackendFuture<'_, RemoteCreatePairingOfferResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .create_pairing_offer(request.payload)
                .map_err(Into::into)
        })
    }

    fn cancel_pairing_offer(
        &self,
        request: MutationRequest<vibex_core::RemoteCancelPairingOfferRequest>,
    ) -> BackendFuture<'_, vibex_core::RemotePairingOfferSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .cancel_pairing_offer(request.payload)
                .map_err(Into::into)
        })
    }

    fn start_lan_pairing(
        &self,
        request: MutationRequest<vibex_core::RemoteStartLanPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let ttl_ms = request
                .payload
                .ttl_ms
                .unwrap_or(vibex_core::DEFAULT_PAIRING_TTL_MS);
            // The controller, not the gateway, owns the window: it probes the
            // Direct route for mobile-compatible TLS and puts the mDNS
            // advertisement up, and it takes both back down on cancel.
            runtime
                .remote_connectivity()
                .start_lan_pairing_window(request.payload.permission_level, ttl_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn start_zero_config_lan_pairing(
        &self,
        request: MutationRequest<vibex_core::RemoteStartLanPairingRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let ttl_ms = request
                .payload
                .ttl_ms
                .unwrap_or(vibex_core::DEFAULT_PAIRING_TTL_MS);
            runtime
                .remote_connectivity()
                .start_zero_config_lan_pairing(request.payload.permission_level, ttl_ms)
                .await
                .map_err(Into::into)
        })
    }

    fn lan_pairing_window(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::RemoteLanPairingWindowSnapshot>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            // The controller owns the rule about which bootstrap is up, so this
            // and the gateway source cannot disagree about the window.
            runtime
                .remote_connectivity()
                .active_lan_pairing_window()
                .map_err(Into::into)
        })
    }

    fn decide_lan_pairing(
        &self,
        request: MutationRequest<vibex_core::RemoteLanPairingDecision>,
    ) -> BackendFuture<'_, vibex_core::RemoteLanPairingWindowSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .decide_active_lan_pairing(&request.payload.request_id, request.payload.approve)
                .map_err(Into::into)
        })
    }

    fn cancel_lan_pairing(&self) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .cancel_active_lan_pairing()
                .await
                .map_err(Into::into)
        })
    }

    fn list_devices(&self) -> BackendFuture<'_, Vec<RemoteDeviceDetail>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .list_devices()
                .map_err(Into::into)
        })
    }

    fn pairing_publications(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::RemotePairingPublicationSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            // Read straight from the controller rather than through
            // `DevicePairing`: the whole point of this read is to answer when
            // there is no route to mint an offer over.
            let publications = runtime.remote_connectivity().pairing_publications().await;
            BackendResult::Ok(publications)
        })
    }

    fn pairing_offer_status(
        &self,
        request: vibex_core::RemotePairingOfferStatusRequest,
    ) -> BackendFuture<'_, vibex_core::RemotePairingOfferSummary> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .gateway()
                .pairing_offer_status(&request.offer_id)
                .map_err(Into::into)
        })
    }

    fn runtime_name(&self) -> BackendFuture<'_, String> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .runtime_display_name()
                .map_err(Into::into)
        })
    }

    fn revoke_device(
        &self,
        request: MutationRequest<RemoteRevokeDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .revoke_device(request.payload)
                .map_err(Into::into)
        })
    }

    fn restore_device(
        &self,
        request: MutationRequest<vibex_core::RemoteRestoreDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .restore_device(request.payload)
                .map_err(Into::into)
        })
    }

    fn delete_device(
        &self,
        request: MutationRequest<vibex_core::RemoteDeleteDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .delete_device(request.payload)
                .map_err(Into::into)
        })
    }

    fn rename_device(
        &self,
        request: MutationRequest<RemoteRenameDeviceRequest>,
    ) -> BackendFuture<'_, RemoteDeviceDetail> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .rename_device(request.payload)
                .map_err(Into::into)
        })
    }

    fn rename_runtime(&self, request: MutationRequest<String>) -> BackendFuture<'_, String> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .rename_runtime(request.payload.trim())
                .map_err(Into::into)
        })
    }

    fn audit_records(
        &self,
        request: RemoteAuditListRequest,
    ) -> BackendFuture<'_, Vec<RemoteAuditRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .management()
                .remote()
                .list_audit(request)
                .map_err(Into::into)
        })
    }

    fn list_devices_with_presence(
        &self,
    ) -> BackendFuture<'_, (Vec<RemoteDeviceDetail>, Vec<vibex_core::DeviceId>)> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let remote = runtime.management().remote();
            let devices = remote.list_devices()?;
            let connected = remote.connected_device_ids();
            Ok((devices, connected))
        })
    }

    fn remote_connectivity_snapshot(
        &self,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.remote_connectivity().snapshot().await)
        })
    }

    fn enable_remote_connectivity_method(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityEnableRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            let controller = runtime.remote_connectivity();
            match request.payload.method {
                vibex_core::RemoteConnectivityMethod::TailscaleServe => {
                    controller
                        .enable_tailscale(request.payload.https_port)
                        .await
                }
                vibex_core::RemoteConnectivityMethod::Direct => {
                    let origin = request.payload.origin.ok_or_else(|| {
                        vibex_core::VibexError::validation(
                            "remote_direct_origin_missing",
                            "Direct HTTPS requires an origin URL",
                        )
                    })?;
                    controller.enable_direct(origin).await
                }
                vibex_core::RemoteConnectivityMethod::SelfHostedRelay => {
                    let origin = request
                        .payload
                        .origin
                        .unwrap_or_else(|| vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string());
                    controller.enable_relay(origin).await
                }
            }
            .map_err(Into::into)
        })
    }

    fn disable_remote_connectivity_method(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityMethod>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .disable_method(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn repair_remote_connectivity_method(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityMethod>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .repair_method(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn disable_all_remote_connectivity(
        &self,
        request: MutationRequest<()>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .disable_all()
                .await
                .map_err(Into::into)
        })
    }

    fn set_local_clients_enabled(
        &self,
        request: MutationRequest<bool>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .set_local_clients_enabled(request.payload)
                .await
                .map_err(Into::into)
        })
    }

    fn probe_relay_info(
        &self,
        origin: String,
    ) -> BackendFuture<'_, vibex_core::RelayPublicationInfo> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .probe_relay_info(&origin)
                .await
                .map_err(Into::into)
        })
    }

    fn record_claimed_pairing_entry(
        &self,
        request: MutationRequest<vibex_core::RemoteConnectivityClaimedEntryRequest>,
    ) -> BackendFuture<'_, vibex_core::RemoteConnectivitySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .remote_connectivity()
                .record_claimed_pairing_entry(&request.payload.offer_id, request.payload.method)
                .await
                .map_err(Into::into)
        })
    }
}

struct NativeBotEventSubscription {
    rx: tokio::sync::broadcast::Receiver<vibex_core::BotEvent>,
}

impl crate::BotEventSubscription for NativeBotEventSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::BotEvent>> {
        Box::pin(async move {
            loop {
                match self.rx.recv().await {
                    Ok(event) => return Ok(Some(event)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(None),
                }
            }
        })
    }
}

struct NativeBotLiveEventSubscription {
    rx: tokio::sync::broadcast::Receiver<vibex_core::BotLiveCoPilotEvent>,
}

impl crate::BotLiveEventSubscription for NativeBotLiveEventSubscription {
    fn next(&mut self) -> BackendFuture<'_, Option<vibex_core::BotLiveCoPilotEvent>> {
        Box::pin(async move {
            loop {
                match self.rx.recv().await {
                    Ok(event) => return Ok(Some(event)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(None),
                }
            }
        })
    }
}

async fn spawn_blocking_bot_query<T, F>(
    bots: vibex_desktop_runtime::BotHandle,
    error_code: &'static str,
    error_message: &'static str,
    op: F,
) -> BackendResult<T>
where
    T: Send + 'static,
    F: FnOnce(vibex_desktop_runtime::BotHandle) -> vibex_core::VibexResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || op(bots))
        .await
        .map_err(|_| BackendError::failed(error_code, error_message))?
        .map_err(Into::into)
}

impl crate::BotBackend for NativeBackend {
    fn subscribe_bot_events(&self) -> BackendResult<Box<dyn crate::BotEventSubscription>> {
        self.runtime.ensure_accepting_actions()?;
        Ok(Box::new(NativeBotEventSubscription {
            rx: self.runtime.bots().subscribe_events(),
        }))
    }

    fn list_bots(&self, include_archived: bool) -> BackendFuture<'_, Vec<vibex_core::BotRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_list_task_failed",
                "the Bot list query task did not complete",
                move |bots| bots.list_bots(include_archived),
            )
            .await
        })
    }

    fn get_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().get_bot(&bot_id).map_err(Into::into)
        })
    }

    fn create_bot(
        &self,
        request: vibex_core::CreateBotRequest,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().create_bot(request).await.map_err(Into::into)
        })
    }

    fn update_bot(
        &self,
        bot_id: vibex_core::BotId,
        mut request: vibex_core::UpdateBotRequest,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            request.bot_id = bot_id;
            runtime
                .bots()
                .update_bot_async(request)
                .await
                .map_err(Into::into)
        })
    }

    fn delete_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().delete_bot(&bot_id).await.map_err(Into::into)
        })
    }

    fn pause_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().pause_bot(&bot_id).await.map_err(Into::into)
        })
    }

    fn resume_bot(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().resume_bot(&bot_id).await.map_err(Into::into)
        })
    }

    fn pause_all_bots(&self) -> BackendFuture<'_, usize> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().pause_all_bots().map_err(Into::into)
        })
    }

    fn resume_all_bots(&self) -> BackendFuture<'_, usize> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().resume_all_bots().await.map_err(Into::into)
        })
    }

    fn start_fresh_home_chat(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .start_fresh_home_chat(&bot_id)
                .await
                .map_err(Into::into)
        })
    }

    fn switch_home_session(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .switch_home_session(&bot_id, &session_id)
                .map_err(Into::into)
        })
    }

    fn create_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        title: Option<String>,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .create_direct_topic(&bot_id, title)
                .await
                .map_err(Into::into)
        })
    }

    fn prepare_standby_topic(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .prepare_standby_topic(&bot_id)
                .await
                .map_err(Into::into)
        })
    }

    fn rename_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
        title: String,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .rename_direct_topic(&bot_id, &session_id, title)
                .map_err(Into::into)
        })
    }

    fn archive_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
        archived: bool,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .archive_direct_topic(&bot_id, &session_id, archived)
                .map_err(Into::into)
        })
    }

    fn delete_direct_topic(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .delete_direct_topic(&bot_id, &session_id)
                .await
                .map_err(Into::into)
        })
    }

    fn fork_btw_to_topic(
        &self,
        bot_id: vibex_core::BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
    ) -> BackendFuture<'_, AgentSession> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .fork_btw_to_topic(&bot_id, &source_session_id, question, answer)
                .await
                .map_err(Into::into)
        })
    }

    fn request_direct_context_reset(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotDirectContextResetState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .request_direct_context_reset(&bot_id, &session_id)
                .map_err(Into::into)
        })
    }

    fn cancel_direct_context_reset(
        &self,
        bot_id: vibex_core::BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotDirectContextResetState> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .cancel_direct_context_reset(&bot_id, &session_id)
                .map_err(Into::into)
        })
    }

    fn list_home_sessions(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotHomeSessionSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_home_sessions_task_failed",
                "the Bot home sessions query task did not complete",
                move |bots| bots.list_home_sessions(&bot_id),
            )
            .await
        })
    }

    fn list_bot_sessions(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotSessionLink>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_sessions_task_failed",
                "the Bot sessions query task did not complete",
                move |bots| bots.list_bot_sessions(&bot_id),
            )
            .await
        })
    }

    fn send_bot_message(
        &self,
        request: vibex_core::SendBotMessageRequest,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .send_bot_message_request(
                    request,
                    "You",
                    "desktop_chat",
                    vibex_core::BotInputAuthority::Owner,
                )
                .await
                .map_err(Into::into)
        })
    }

    fn steer_bot_message(
        &self,
        request: MutationRequest<SteerAgentMessageRequest>,
    ) -> BackendFuture<'_, SteerAgentMessageResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            request.validate()?;
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .steer_bot_message(request.payload, "You", "desktop_chat")
                .await
                .map_err(Into::into)
        })
    }

    fn get_bot_status(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, vibex_core::BotStatusSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_status_task_failed",
                "the Bot status query task did not complete",
                move |bots| bots.get_bot_status(&bot_id),
            )
            .await
        })
    }

    fn list_bot_statuses(&self) -> BackendFuture<'_, Vec<vibex_core::BotStatusSnapshot>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_statuses_task_failed",
                "the Bot statuses query task did not complete",
                |bots| bots.list_bot_statuses(),
            )
            .await
        })
    }

    fn list_needs_you(
        &self,
        bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotNeedsYouEntry>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_needs_you_task_failed",
                "the Bot needs-you query task did not complete",
                move |bots| bots.list_needs_you(bot_id.as_ref()),
            )
            .await
        })
    }

    fn mark_inbox_state(
        &self,
        _bot_id: vibex_core::BotId,
        item_key: String,
        state: vibex_core::BotInboxMarkState,
    ) -> BackendFuture<'_, vibex_core::BotInboxMark> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .mark_inbox_state("needs_you", &item_key, state)
                .map_err(Into::into)
        })
    }

    fn memory_snapshot(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, vibex_core::BotMemorySnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_memory_snapshot_task_failed",
                "the Bot memory snapshot query task did not complete",
                move |bots| bots.memory_snapshot(&bot_id, None),
            )
            .await
        })
    }

    fn save_memory(
        &self,
        request: vibex_core::SaveBotMemoryRequest,
    ) -> BackendFuture<'_, vibex_core::BotMemoryJournalEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .save_memory_request(request, vibex_core::BotInputAuthority::Owner)
                .map_err(Into::into)
        })
    }

    fn forget_memory(
        &self,
        request: vibex_core::ForgetBotMemoryRequest,
    ) -> BackendFuture<'_, Option<vibex_core::BotMemoryJournalEntry>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .forget_memory(
                    &request.bot_id,
                    request.scope,
                    None,
                    request.topic.as_deref(),
                    &request.target,
                )
                .map_err(Into::into)
        })
    }

    fn undo_memory(
        &self,
        bot_id: vibex_core::BotId,
        entry_id: String,
    ) -> BackendFuture<'_, vibex_core::BotMemoryJournalEntry> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .undo_memory(&bot_id, &entry_id)
                .map_err(Into::into)
        })
    }

    fn resolve_soul_drift(
        &self,
        bot_id: vibex_core::BotId,
        resolution: vibex_core::BotSoulDriftResolution,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .resolve_soul_drift(&bot_id, resolution)
                .map_err(Into::into)
        })
    }

    fn list_items(
        &self,
        bot_id: vibex_core::BotId,
        include_closed: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotItem>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_items(&bot_id, include_closed)
                .map_err(Into::into)
        })
    }

    fn snooze_item(
        &self,
        item_id: vibex_core::BotItemId,
        until_ms: i64,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .snooze_item(&item_id, until_ms)
                .map_err(Into::into)
        })
    }

    fn dismiss_item(
        &self,
        item_id: vibex_core::BotItemId,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().dismiss_item(&item_id).map_err(Into::into)
        })
    }

    fn accept_offer(
        &self,
        bot_id: vibex_core::BotId,
        offer_key: String,
        grant_project_id: Option<ProjectId>,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .accept_offer_with_project(&bot_id, &offer_key, grant_project_id)
                .map_err(Into::into)
        })
    }

    fn dismiss_offer(
        &self,
        bot_id: vibex_core::BotId,
        offer_key: String,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .dismiss_offer(&bot_id, &offer_key)
                .map_err(Into::into)
        })
    }

    fn list_waits(&self, bot_id: vibex_core::BotId) -> BackendFuture<'_, Vec<vibex_core::BotWait>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().list_waits(&bot_id, true).map_err(Into::into)
        })
    }

    fn cancel_wait(&self, wait_id: vibex_core::BotWaitId) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().cancel_wait(&wait_id).map_err(Into::into)
        })
    }

    fn hand_over_workspace(
        &self,
        request: vibex_core::HandOverWorkspaceRequest,
    ) -> BackendFuture<'_, vibex_core::HandOverWorkspaceResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .hand_over_workspace(request)
                .await
                .map_err(Into::into)
        })
    }

    fn hand_over_session(
        &self,
        request: vibex_core::HandOverSessionRequest,
    ) -> BackendFuture<'_, vibex_core::HandOverSessionResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .hand_over_session(request)
                .await
                .map_err(Into::into)
        })
    }

    fn release_managed_session(
        &self,
        bot_id: vibex_core::BotId,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, Option<vibex_core::BotManagedSessionRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .release_managed_session(&bot_id, &session_id)
                .map_err(Into::into)
        })
    }

    fn resume_managed_session(
        &self,
        bot_id: vibex_core::BotId,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, vibex_core::BotManagedSessionRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .resume_managed_session(&bot_id, &session_id)
                .map_err(Into::into)
        })
    }

    fn list_managed_sessions(
        &self,
        bot_id: Option<vibex_core::BotId>,
        include_released: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotManagedSessionSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_managed_sessions_task_failed",
                "the Bot managed sessions query task did not complete",
                move |bots| bots.list_managed_sessions(bot_id.as_ref(), include_released),
            )
            .await
        })
    }

    fn update_item_status(
        &self,
        item_id: vibex_core::BotItemId,
        status: vibex_core::BotItemStatus,
        summary: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotItem> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .update_item_status(&item_id, status, summary)
                .map_err(Into::into)
        })
    }

    fn get_today_digest(
        &self,
        bot_id: Option<vibex_core::BotId>,
        window_hours: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::BotTodayDigest> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_today_digest_task_failed",
                "the Bot today digest query task did not complete",
                move |bots| bots.get_today_digest(bot_id.as_ref(), window_hours),
            )
            .await
        })
    }

    fn run_tidy_up(
        &self,
        bot_id: vibex_core::BotId,
        proposal: vibex_core::BotTidyUpProposal,
    ) -> BackendFuture<'_, vibex_core::BotTidyUpOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .run_tidy_up(&bot_id, &proposal)
                .map_err(Into::into)
        })
    }

    fn list_suggestions(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotUpNextSuggestion>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_suggestions_task_failed",
                "the Bot suggestions query task did not complete",
                move |bots| bots.list_suggestions(&bot_id),
            )
            .await
        })
    }

    fn update_suggestion(
        &self,
        bot_id: vibex_core::BotId,
        suggestion_id: String,
        status: vibex_core::BotSuggestionStatus,
    ) -> BackendFuture<'_, vibex_core::BotUpNextSuggestion> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .update_suggestion_status(&bot_id, &suggestion_id, status)
                .map_err(Into::into)
        })
    }

    fn ask_btw(
        &self,
        request: vibex_core::BotBtwRequest,
    ) -> BackendFuture<'_, vibex_core::BotBtwResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().ask_btw(request).await.map_err(Into::into)
        })
    }

    fn export_bundle(
        &self,
        bot_id: vibex_core::BotId,
        include_memory: bool,
    ) -> BackendFuture<'_, vibex_core::BotExportBundleResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .export_bundle(&bot_id, include_memory)
                .map_err(Into::into)
        })
    }

    fn import_bundle(
        &self,
        archive_base64: String,
        name_override: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .import_bundle(&archive_base64, name_override)
                .await
                .map_err(Into::into)
        })
    }

    fn collaborate_between_bots(
        &self,
        request: vibex_core::BotPeerCollaborationRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerCollaborationOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .collaborate_between_bots(request)
                .await
                .map_err(Into::into)
        })
    }

    fn create_bot_room(
        &self,
        request: vibex_core::CreateBotRoomRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().create_bot_room(request).map_err(Into::into)
        })
    }

    fn update_bot_room(
        &self,
        request: vibex_core::UpdateBotRoomRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().update_bot_room(request).map_err(Into::into)
        })
    }

    fn delete_bot_room(&self, room_id: String) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().delete_bot_room(&room_id).map_err(Into::into)
        })
    }

    fn list_bot_rooms(&self) -> BackendFuture<'_, Vec<vibex_core::BotRoomRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_rooms_task_failed",
                "the Bot rooms query task did not complete",
                |bots| bots.list_bot_rooms(),
            )
            .await
        })
    }

    fn list_bot_room_messages(
        &self,
        room_id: String,
        limit: Option<usize>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomMessage>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_bot_room_messages(&room_id, limit)
                .map_err(Into::into)
        })
    }

    fn route_bot_room_message(
        &self,
        room_id: String,
        sender_label: String,
        text: String,
        peer_requested_bot_ids: Vec<vibex_core::BotId>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRouteOutcome> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .route_bot_room_message(&room_id, &sender_label, text, peer_requested_bot_ids)
                .await
                .map_err(Into::into)
        })
    }

    fn list_bot_routines(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::ScheduledTask>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_routines_task_failed",
                "the Bot routines query task did not complete",
                move |bots| bots.list_bot_routines(&bot_id),
            )
            .await
        })
    }

    fn create_bot_routine(
        &self,
        request: vibex_core::CreateBotRoutineRequest,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .create_bot_routine(request)
                .map_err(Into::into)
        })
    }

    fn set_bot_routine_paused(
        &self,
        task_id: vibex_core::ScheduledTaskId,
        paused: bool,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .set_bot_routine_paused(&task_id, paused)
                .map_err(Into::into)
        })
    }

    fn delete_bot_routine(
        &self,
        task_id: vibex_core::ScheduledTaskId,
    ) -> BackendFuture<'_, vibex_core::ScheduledTask> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .delete_bot_routine(&task_id)
                .map_err(Into::into)
        })
    }

    fn run_bot_routine_now(
        &self,
        bot_id: vibex_core::BotId,
        task_id: vibex_core::ScheduledTaskId,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .run_bot_routine_now(&bot_id, &task_id)
                .await
                .map(|_| ())
                .map_err(Into::into)
        })
    }

    fn list_bot_workspace_files(
        &self,
        bot_id: vibex_core::BotId,
        relative_dir: Option<String>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotWorkspaceFileEntry>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_workspace_files_task_failed",
                "the Bot workspace listing task did not complete",
                move |bots| bots.list_bot_workspace_files(&bot_id, relative_dir.as_deref()),
            )
            .await
        })
    }

    fn read_bot_workspace_file(
        &self,
        bot_id: vibex_core::BotId,
        relative_path: String,
        max_bytes: Option<usize>,
    ) -> BackendFuture<'_, String> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_workspace_file_read_task_failed",
                "the Bot workspace file read task did not complete",
                move |bots| bots.read_bot_workspace_file(&bot_id, &relative_path, max_bytes),
            )
            .await
        })
    }

    fn read_bot_doc(
        &self,
        bot_id: vibex_core::BotId,
        doc: vibex_core::BotDocKind,
    ) -> BackendFuture<'_, vibex_core::BotDocReadResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_doc_read_task_failed",
                "the Bot document read task did not complete",
                move |bots| bots.read_bot_doc(&bot_id, &doc),
            )
            .await
        })
    }

    fn write_bot_doc(
        &self,
        bot_id: vibex_core::BotId,
        doc: vibex_core::BotDocKind,
        content: String,
    ) -> BackendFuture<'_, vibex_core::BotDocWriteResponse> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            spawn_blocking_bot_query(
                runtime.bots(),
                "bot_doc_write_task_failed",
                "the Bot document write task did not complete",
                move |bots| bots.write_bot_doc(&bot_id, &doc, &content),
            )
            .await
        })
    }

    fn run_dream_distillation(
        &self,
        bot_id: vibex_core::BotId,
        apply_immediately: bool,
    ) -> BackendFuture<'_, vibex_core::BotDreamReport> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .run_dream_distillation(&bot_id, apply_immediately)
                .map_err(Into::into)
        })
    }

    fn list_peer_instances(&self) -> BackendFuture<'_, Vec<vibex_core::PeerInstanceSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().list_peer_instances().map_err(Into::into)
        })
    }

    fn upsert_peer_instance(
        &self,
        request: vibex_core::UpsertPeerInstanceRequest,
    ) -> BackendFuture<'_, vibex_core::PeerInstanceRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .upsert_peer_instance(request)
                .map_err(Into::into)
        })
    }

    fn remove_peer_instance(&self, instance_id: String) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .remove_peer_instance(&instance_id)
                .map_err(Into::into)
        })
    }

    fn list_remote_grants(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteGrant>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_remote_grants(&bot_id)
                .map_err(Into::into)
        })
    }

    fn set_remote_grant(
        &self,
        request: vibex_core::SetBotRemoteGrantRequest,
    ) -> BackendFuture<'_, vibex_core::BotRemoteGrant> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().set_remote_grant(request).map_err(Into::into)
        })
    }

    fn remove_remote_grant(&self, grant_id: String) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .remove_remote_grant(&grant_id)
                .map_err(Into::into)
        })
    }

    fn set_bot_peer_link_preset(
        &self,
        bot_id: vibex_core::BotId,
        preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, vibex_core::BotRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .set_bot_peer_link_preset(&bot_id, preset)
                .map_err(Into::into)
        })
    }

    fn list_bot_peer_link_overrides(
        &self,
        bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerLinkOverride>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .bots()
                .list_bot_peer_link_overrides(&bot_id)
                .map_err(Into::into)
        })
    }

    fn upsert_bot_peer_link_override(
        &self,
        request: vibex_core::UpsertBotPeerLinkOverrideRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerLinkOverride> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .upsert_bot_peer_link_override(request)
                .map_err(Into::into)
        })
    }

    fn remove_bot_peer_link_override(
        &self,
        bot_id: vibex_core::BotId,
        instance_id: String,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .remove_bot_peer_link_override(&bot_id, &instance_id)
                .map_err(Into::into)
        })
    }

    fn list_peer_inbound_collaborations(
        &self,
        bot_id: vibex_core::BotId,
        include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerInboundCollaborationRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .bots()
                .list_peer_inbound_collaborations(&bot_id, include_terminal)
                .map_err(Into::into)
        })
    }

    fn resolve_peer_inbound_collaboration(
        &self,
        collaboration_id: String,
        action: vibex_core::ResolvePeerInboundAction,
    ) -> BackendFuture<'_, vibex_core::BotPeerInboundCollaborationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .resolve_peer_inbound_collaboration(&collaboration_id, action)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_peer_collaboration(
        &self,
        delegation_id: String,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .cancel_peer_collaboration(&delegation_id)
                .map_err(Into::into)
        })
    }

    fn approve_outbound_peer_consensus(
        &self,
        delegation_id: String,
        approved: bool,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .approve_outbound_peer_consensus(&delegation_id, approved)
                .map_err(Into::into)
        })
    }

    fn promote_peer_collaboration_to_room(
        &self,
        delegation_id: String,
        title: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .promote_peer_collaboration_to_room(&delegation_id, title)
                .map_err(Into::into)
        })
    }

    fn list_bot_room_shared_items(
        &self,
        room_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomSharedItemRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime
                .bots()
                .list_bot_room_shared_items(&room_id)
                .map_err(Into::into)
        })
    }

    fn upsert_bot_room_shared_item(
        &self,
        request: vibex_core::UpsertBotRoomSharedItemRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomSharedItemRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .upsert_bot_room_shared_item(request)
                .map_err(Into::into)
        })
    }

    fn delete_bot_room_shared_item(
        &self,
        room_id: String,
        item_id: String,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .delete_bot_room_shared_item(&room_id, &item_id)
                .map_err(Into::into)
        })
    }

    fn list_remote_delegations(
        &self,
        bot_id: Option<vibex_core::BotId>,
        include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteDelegationRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_remote_delegations(bot_id.as_ref(), include_terminal)
                .map_err(Into::into)
        })
    }

    fn resolve_remote_approval(
        &self,
        local_approval_id: String,
        response: vibex_core::PermissionResponseKind,
        note: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRemoteApprovalRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .resolve_remote_approval(&local_approval_id, response, note)
                .await
                .map_err(Into::into)
        })
    }

    fn read_remote_delegation_timeline(
        &self,
        delegation_id: String,
        after_sequence: Option<i64>,
        limit: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::TimelinePage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .read_remote_delegation_timeline(&delegation_id, after_sequence, limit)
                .await
                .map_err(Into::into)
        })
    }

    fn list_remote_discoverable_peer_bots(
        &self,
        instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::DiscoverablePeerBotSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_remote_discoverable_peer_bots(&instance_id)
                .await
                .map_err(Into::into)
        })
    }

    fn list_peer_workspaces(
        &self,
        instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerWorkspaceSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_peer_workspaces(&instance_id)
                .await
                .map_err(Into::into)
        })
    }

    fn list_peer_direct_messages(
        &self,
        instance_id: String,
        remote_bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerDirectChatMessage>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .list_peer_direct_messages(&instance_id, &remote_bot_id)
                .map_err(Into::into)
        })
    }

    fn send_peer_direct_message(
        &self,
        request: vibex_core::SendPeerDirectChatRequest,
    ) -> BackendFuture<'_, vibex_core::PeerDirectChatMessage> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .send_peer_direct_message(request)
                .await
                .map_err(Into::into)
        })
    }

    fn clear_peer_direct_messages(
        &self,
        instance_id: String,
        remote_bot_id: vibex_core::BotId,
    ) -> BackendFuture<'_, usize> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .clear_peer_direct_messages(&instance_id, &remote_bot_id)
                .map_err(Into::into)
        })
    }

    fn list_inbound_peer_links(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::InboundPeerLinkSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bots().list_inbound_peer_links().map_err(Into::into)
        })
    }

    fn push_reciprocal_peer_link(
        &self,
        instance_id: String,
        pairing_link: String,
        sender_display_name: Option<String>,
        default_preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bots()
                .push_reciprocal_peer_link(
                    &instance_id,
                    pairing_link,
                    sender_display_name,
                    default_preset,
                )
                .await
                .map_err(Into::into)
        })
    }

    fn list_cloud_assistant_connectors(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConnectorSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.cloud_assistants().list_connectors())
        })
    }

    fn list_cloud_assistant_accounts(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantAccountView>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .list_accounts()
                .map_err(Into::into)
        })
    }

    fn connect_cloud_assistant(
        &self,
        request: vibex_core::CloudAssistantConnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantConnectResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .connect_account(request)
                .await
                .map_err(Into::into)
        })
    }

    fn reconnect_cloud_assistant(
        &self,
        request: vibex_core::CloudAssistantReconnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .reconnect_account(request)
                .await
                .map_err(Into::into)
        })
    }

    fn disconnect_cloud_assistant(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, bool> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .disconnect_account(&account_id)
                .await
                .map_err(Into::into)
        })
    }

    fn update_cloud_assistant_account(
        &self,
        request: vibex_core::CloudAssistantAccountUpdateRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .update_account(request)
                .map_err(Into::into)
        })
    }

    fn list_cloud_assistant_conversations(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConversationView>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .list_conversations(&account_id)
                .await
                .map_err(Into::into)
        })
    }

    fn open_cloud_assistant_conversation(
        &self,
        request: vibex_core::CloudAssistantOpenConversationRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantOpenConversationResult> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .open_conversation(request)
                .await
                .map_err(Into::into)
        })
    }

    fn retry_cloud_assistant_sync(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .retry_sync(&account_id)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_cloud_assistant_turn(
        &self,
        account_id: vibex_core::CloudAssistantAccountId,
        session_id: Option<vibex_core::VibexSessionId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .cancel_turn(&account_id, session_id.as_ref())
                .await
                .map_err(Into::into)
        })
    }

    fn list_cloud_assistant_handoffs(
        &self,
        bot_id: Option<vibex_core::BotId>,
        active_only: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffRecord>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .list_handoffs(bot_id.as_ref(), active_only)
                .map_err(Into::into)
        })
    }

    fn resolve_cloud_assistant_approval(
        &self,
        request: vibex_core::CloudAssistantResolveApprovalRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantApprovalTicket> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .resolve_approval(request)
                .await
                .map_err(Into::into)
        })
    }

    fn resolve_cloud_assistant_handoff_consent(
        &self,
        request: vibex_core::CloudAssistantResolveHandoffConsentRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .resolve_handoff_consent(request)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_cloud_assistant_handoff(
        &self,
        handoff_id: String,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .cancel_handoff(&handoff_id)
                .await
                .map_err(Into::into)
        })
    }

    fn list_cloud_assistant_handoff_grants(
        &self,
        target_account_id: Option<vibex_core::CloudAssistantAccountId>,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffGrant>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .list_handoff_grants(target_account_id.as_ref())
                .map_err(Into::into)
        })
    }

    fn update_cloud_assistant_handoff_grant(
        &self,
        request: vibex_core::CloudAssistantHandoffGrantRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffGrant> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .cloud_assistants()
                .update_handoff_grant(request)
                .map_err(Into::into)
        })
    }

    fn subscribe_bot_live_events(&self) -> BackendResult<Box<dyn crate::BotLiveEventSubscription>> {
        self.runtime.ensure_accepting_actions()?;
        Ok(Box::new(NativeBotLiveEventSubscription {
            rx: self.runtime.bot_live().subscribe_events(),
        }))
    }

    fn probe_bot_live_capabilities(
        &self,
    ) -> BackendFuture<'_, vibex_core::BotLivePlatformCapabilities> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.bot_live().probe_capabilities().await)
        })
    }

    fn get_bot_live_snapshot(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::BotLiveCoPilotSnapshot>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            Ok(runtime.bot_live().snapshot().await)
        })
    }

    fn start_bot_live_copilot(
        &self,
        request: vibex_core::StartBotLiveCoPilotRequest,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .start_session(request)
                .await
                .map_err(Into::into)
        })
    }

    fn stop_bot_live_copilot(
        &self,
        reason: Option<String>,
    ) -> BackendFuture<'_, Option<vibex_core::BotLiveSummary>> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let reason = reason.as_deref().unwrap_or("owner_closed");
            runtime
                .bot_live()
                .stop_session(reason)
                .await
                .map_err(Into::into)
        })
    }

    fn send_bot_live_text(&self, text: String) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .send_user_text(text)
                .await
                .map_err(Into::into)
        })
    }

    fn set_bot_live_mode(
        &self,
        mode: vibex_core::BotLiveCoPilotMode,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bot_live().set_mode(mode).await.map_err(Into::into)
        })
    }

    fn set_bot_live_muted(
        &self,
        muted: bool,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .set_muted(muted)
                .await
                .map_err(Into::into)
        })
    }

    fn pause_bot_live_copilot(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bot_live().pause().await.map_err(Into::into)
        })
    }

    fn resume_bot_live_copilot(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime.bot_live().resume().await.map_err(Into::into)
        })
    }

    fn hard_stop_bot_live_copilot(
        &self,
        reason: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let reason = reason.as_deref().unwrap_or("owner_hard_stop");
            runtime
                .bot_live()
                .hard_stop(reason)
                .await
                .map_err(Into::into)
        })
    }

    fn resolve_bot_live_confirm(
        &self,
        request_id: String,
        approved: bool,
        source: vibex_core::BotLiveConfirmSource,
    ) -> BackendFuture<'_, vibex_core::BotLiveConfirmResolution> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .resolve_confirm(&request_id, approved, source, false)
                .await
                .map_err(Into::into)
        })
    }

    fn set_bot_live_confirm_hover(&self, hovered: bool) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .set_confirm_hover_paused(hovered)
                .await
                .map_err(Into::into)
        })
    }

    fn ingest_bot_live_pointer_click(&self, x: f64, y: f64) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            let _ = runtime
                .bot_live()
                .ingest_pointer_click((x, y), vibex_core::unix_timestamp_ms())
                .await?;
            Ok(())
        })
    }

    fn ingest_bot_live_circle_region(
        &self,
        rect: vibex_core::ComputerRect,
    ) -> BackendFuture<'_, vibex_core::DeicticPointerContext> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .ingest_circle_region(rect, vibex_core::unix_timestamp_ms())
                .await
                .map_err(Into::into)
        })
    }

    fn set_bot_live_capture_scope(
        &self,
        scope: vibex_core::BotLiveCaptureScope,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .set_capture_scope(scope)
                .await
                .map_err(Into::into)
        })
    }

    fn replay_bot_live_demo(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .replay_demo_recording()
                .await
                .map_err(Into::into)
        })
    }

    fn save_bot_live_demo(
        &self,
        topic: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .save_demo_recording_to_memory(topic)
                .await
                .map_err(Into::into)
        })
    }

    fn clear_bot_live_demo(&self) -> BackendFuture<'_, vibex_core::BotLiveCoPilotSnapshot> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            runtime.ensure_accepting_actions()?;
            runtime
                .bot_live()
                .clear_demo_recording()
                .await
                .map_err(Into::into)
        })
    }
}

impl crate::ForgeBackend for NativeBackend {
    fn probe_readiness(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<
        '_,
        (
            vibex_core::ForgeReadiness,
            vibex_core::ForgeCapabilities,
            Option<vibex_core::ForgeRepoRef>,
        ),
    > {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .probe_readiness(&workspace_id)
                .await
                .map_err(Into::into)
        })
    }

    fn bind_workspace_account(
        &self,
        workspace_id: WorkspaceId,
        account_login: Option<String>,
    ) -> BackendFuture<'_, vibex_core::ForgeWorkspaceBinding> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .bind_workspace_account(&workspace_id, account_login)
                .await
                .map_err(Into::into)
        })
    }

    fn discover_conventions(
        &self,
        workspace_id: WorkspaceId,
        changed_paths: Vec<String>,
    ) -> BackendFuture<'_, vibex_core::ForgeRepoConventions> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .discover_conventions(&workspace_id, &changed_paths)
                .await
                .map_err(Into::into)
        })
    }

    fn get_branch_status(
        &self,
        workspace_id: WorkspaceId,
        branch_override: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BranchForgeStatus> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .get_branch_status(&workspace_id, branch_override)
                .await
                .map_err(Into::into)
        })
    }

    fn list_change_requests(
        &self,
        query: vibex_core::ChangeRequestListQuery,
    ) -> BackendFuture<'_, vibex_core::ChangeRequestPage> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_change_requests(query).await.map_err(Into::into) })
    }

    fn get_change_request_detail(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
    ) -> BackendFuture<'_, vibex_core::ChangeRequestDetail> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .get_change_request_detail(workspace_id.as_ref(), repo, number)
                .await
                .map_err(Into::into)
        })
    }

    fn get_change_request_diff(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
        head_sha: Option<String>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeDiffFile>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .get_change_request_diff(workspace_id.as_ref(), repo, number, head_sha)
                .await
                .map_err(Into::into)
        })
    }

    fn list_issues(
        &self,
        query: vibex_core::IssueListQuery,
    ) -> BackendFuture<'_, vibex_core::IssuePage> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_issues(query).await.map_err(Into::into) })
    }

    fn get_issue_detail(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        number: u64,
    ) -> BackendFuture<'_, vibex_core::ForgeIssueDetail> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .get_issue_detail(workspace_id.as_ref(), repo, number)
                .await
                .map_err(Into::into)
        })
    }

    fn list_ci_runs(
        &self,
        query: vibex_core::CiRunListQuery,
    ) -> BackendFuture<'_, vibex_core::CiRunPage> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_ci_runs(query).await.map_err(Into::into) })
    }

    fn list_ci_run_jobs(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCiJob>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_ci_run_jobs(workspace_id.as_ref(), repo, run_id)
                .await
                .map_err(Into::into)
        })
    }

    fn get_failed_log_tail(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
        max_bytes: usize,
    ) -> BackendFuture<'_, vibex_core::RedactedLogTail> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .get_failed_log_tail(workspace_id.as_ref(), repo, run_id, max_bytes)
                .await
                .map_err(Into::into)
        })
    }

    fn list_releases(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeReleaseSummary>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_releases(workspace_id.as_ref(), repo, limit)
                .await
                .map_err(Into::into)
        })
    }

    fn get_release(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        tag_name: String,
    ) -> BackendFuture<'_, vibex_core::ForgeReleaseDetail> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .get_release(workspace_id.as_ref(), repo, &tag_name)
                .await
                .map_err(Into::into)
        })
    }

    fn create_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .create_change_request(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn submit_review(
        &self,
        idempotency_key: String,
        input: vibex_core::SubmitReviewInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .submit_review(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn reply_review_thread(
        &self,
        idempotency_key: String,
        input: vibex_core::ReplyReviewThreadInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .reply_review_thread(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn set_review_thread_resolved(
        &self,
        idempotency_key: String,
        input: vibex_core::SetReviewThreadResolvedInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .set_review_thread_resolved(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn merge_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::MergeChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .merge_change_request(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn post_comment(
        &self,
        idempotency_key: String,
        input: vibex_core::PostCommentInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .post_comment(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn create_issue(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateIssueInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .create_issue(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn update_forge_entity(
        &self,
        idempotency_key: String,
        input: vibex_core::UpdateForgeEntityInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .update_forge_entity(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn set_issue_state(
        &self,
        idempotency_key: String,
        input: vibex_core::SetIssueStateInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .set_issue_state(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn update_project_item_status(
        &self,
        idempotency_key: String,
        input: vibex_core::UpdateProjectItemStatusInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .update_project_item_status(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn add_project_draft_issue(
        &self,
        idempotency_key: String,
        input: vibex_core::AddProjectDraftIssueInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .add_project_draft_issue(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn rerun_ci(
        &self,
        idempotency_key: String,
        input: vibex_core::RerunCiInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .rerun_ci(&idempotency_key, input)
                .await
                .map_err(Into::into)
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
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .add_review_draft(
                    &repo_key,
                    pr_number,
                    &head_sha,
                    &file_path,
                    line_number,
                    side.as_deref(),
                    &body,
                )
                .map_err(Into::into)
        })
    }

    fn list_review_drafts(
        &self,
        repo_key: String,
        pr_number: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeReviewDraft>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_review_drafts(&repo_key, pr_number)
                .map_err(Into::into)
        })
    }

    fn delete_review_draft(&self, draft_id: String) -> BackendFuture<'_, bool> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.delete_review_draft(&draft_id).map_err(Into::into) })
    }

    fn set_file_viewed(
        &self,
        repo_key: String,
        pr_number: u64,
        head_sha: String,
        file_path: String,
        viewed: bool,
    ) -> BackendFuture<'_, ()> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .set_file_viewed(&repo_key, pr_number, &head_sha, &file_path, viewed)
                .map_err(Into::into)
        })
    }

    fn link_session(
        &self,
        input: vibex_core::LinkSessionForgeInput,
    ) -> BackendFuture<'_, vibex_core::SessionForgeLink> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.link_session(input).map_err(Into::into) })
    }

    fn list_session_links(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Vec<vibex_core::SessionForgeLink>> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_session_links(&session_id).map_err(Into::into) })
    }

    fn dismiss_session_link(&self, link_id: String) -> BackendFuture<'_, bool> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.dismiss_session_link(&link_id).map_err(Into::into) })
    }

    fn list_pending_cleanup_offers(&self) -> BackendFuture<'_, Vec<vibex_core::MergeCleanupOffer>> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_pending_cleanup_offers().map_err(Into::into) })
    }

    fn decide_cleanup_offer(
        &self,
        input: vibex_core::MergeCleanupDecisionInput,
    ) -> BackendFuture<'_, vibex_core::MergeCleanupOffer> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.decide_cleanup_offer(input).map_err(Into::into) })
    }

    fn dispatch_issue_to_bot(
        &self,
        input: vibex_core::DispatchIssueToBotInput,
    ) -> BackendFuture<'_, vibex_core::DispatchedBotItemSummary> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.dispatch_issue_to_bot(input).await.map_err(Into::into) })
    }

    fn list_project_boards(
        &self,
        workspace_id: Option<vibex_core::WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeProjectBoard>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_project_boards(workspace_id.as_ref(), repo, limit)
                .await
                .map_err(Into::into)
        })
    }

    fn close_change_request(
        &self,
        idempotency_key: String,
        input: vibex_core::CloseChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .close_change_request(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn preview_pr(
        &self,
        input: vibex_core::PreviewPrInput,
    ) -> BackendFuture<'_, vibex_core::PreviewPrOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.preview_pr(input).await.map_err(Into::into) })
    }

    fn teardown_pr_preview(
        &self,
        input: vibex_core::TeardownPrPreviewInput,
    ) -> BackendFuture<'_, ()> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.teardown_pr_preview(input).map_err(Into::into) })
    }

    fn reconcile_unknown_ledger(
        &self,
    ) -> BackendFuture<'_, vibex_core::ForgeLedgerReconcileSummary> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .reconcile_unknown_ledger_entries()
                .await
                .map_err(Into::into)
        })
    }

    fn list_repo_labels(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeRepoLabel>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_repo_labels(workspace_id.as_ref(), repo)
                .await
                .map_err(Into::into)
        })
    }

    fn add_reaction(
        &self,
        idempotency_key: String,
        input: vibex_core::AddForgeReactionInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .add_reaction(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn list_repo_stewards(&self) -> BackendFuture<'_, Vec<vibex_core::RepoStewardBinding>> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_repo_stewards().map_err(Into::into) })
    }

    fn bind_repo_steward(
        &self,
        input: vibex_core::BindRepoStewardInput,
    ) -> BackendFuture<'_, vibex_core::BindRepoStewardOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.bind_repo_steward(input).map_err(Into::into) })
    }

    fn unbind_repo_steward(&self, repo_key: String) -> BackendFuture<'_, bool> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.unbind_repo_steward(&repo_key).map_err(Into::into) })
    }

    fn set_repo_steward_enabled(
        &self,
        repo_key: String,
        enabled: bool,
    ) -> BackendFuture<'_, Option<vibex_core::RepoStewardBinding>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .set_repo_steward_enabled(&repo_key, enabled)
                .map_err(Into::into)
        })
    }

    fn set_bot_repo_grant(
        &self,
        input: vibex_core::SetBotRepoGrantInput,
    ) -> BackendFuture<'_, vibex_core::BotForgeRepoGrant> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.set_bot_repo_grant(input).map_err(Into::into) })
    }

    fn list_bot_repo_grants(
        &self,
        bot_id: Option<vibex_core::BotId>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotForgeRepoGrant>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_bot_repo_grants(bot_id.as_ref())
                .map_err(Into::into)
        })
    }

    fn list_github_app_profiles(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeGitHubAppProfile>> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.list_github_app_profiles().map_err(Into::into) })
    }

    fn save_github_app_profile(
        &self,
        input: vibex_core::SaveForgeGitHubAppProfileInput,
    ) -> BackendFuture<'_, vibex_core::SaveForgeGitHubAppProfileOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .save_github_app_profile(input)
                .await
                .map_err(Into::into)
        })
    }

    fn delete_github_app_profile(&self, profile_id: String) -> BackendFuture<'_, bool> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .delete_github_app_profile(&profile_id)
                .await
                .map_err(Into::into)
        })
    }

    fn resolve_github_app_installation(
        &self,
        profile_id: String,
        repo: vibex_core::ForgeRepoRef,
    ) -> BackendFuture<'_, vibex_core::ResolveGitHubAppInstallationOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .resolve_github_app_installation(&profile_id, &repo)
                .await
                .map_err(Into::into)
        })
    }

    fn list_automation_runs(
        &self,
        repo_key: Option<String>,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeAutomationRun>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_automation_runs(repo_key.as_deref(), limit)
                .map_err(Into::into)
        })
    }

    fn run_ai_pr_review(
        &self,
        input: vibex_core::RunAiPrReviewInput,
    ) -> BackendFuture<'_, vibex_core::AiPrReviewOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.run_ai_pr_review(input).await.map_err(Into::into) })
    }

    fn draft_change_request_description(
        &self,
        input: vibex_core::DraftChangeRequestInput,
    ) -> BackendFuture<'_, vibex_core::DraftChangeRequestOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .draft_change_request_description(input)
                .await
                .map_err(Into::into)
        })
    }

    fn list_steward_workflows(
        &self,
        repo_key: Option<String>,
        active_only: bool,
        limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeStewardWorkflow>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_steward_workflows(repo_key.as_deref(), active_only, limit)
                .map_err(Into::into)
        })
    }

    fn list_workflows(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeWorkflowDefinition>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_workflows(workspace_id.as_ref(), repo)
                .await
                .map_err(Into::into)
        })
    }

    fn dispatch_workflow(
        &self,
        idempotency_key: String,
        input: vibex_core::DispatchWorkflowInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .dispatch_workflow(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn cancel_ci_run(
        &self,
        idempotency_key: String,
        input: vibex_core::CancelCiRunInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .cancel_ci_run(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }

    fn list_check_annotations(
        &self,
        workspace_id: Option<WorkspaceId>,
        repo: Option<vibex_core::ForgeRepoRef>,
        run_id: u64,
    ) -> BackendFuture<'_, Vec<vibex_core::ForgeCheckAnnotation>> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .list_check_annotations(workspace_id.as_ref(), repo, run_id)
                .await
                .map_err(Into::into)
        })
    }

    fn triage_ci_run(
        &self,
        input: vibex_core::TriageCiRunInput,
    ) -> BackendFuture<'_, vibex_core::CiTriageOutcome> {
        let forge = self.runtime.forge();
        Box::pin(async move { forge.triage_ci_run(input).await.map_err(Into::into) })
    }

    fn create_release_draft(
        &self,
        idempotency_key: String,
        input: vibex_core::CreateReleaseDraftInput,
    ) -> BackendFuture<'_, vibex_core::ForgeActionReceipt> {
        let forge = self.runtime.forge();
        Box::pin(async move {
            forge
                .create_release_draft(&idempotency_key, input)
                .await
                .map_err(Into::into)
        })
    }
}

async fn run_plugin_service_blocking<T, F>(
    home_dir: std::path::PathBuf,
    db_path: std::path::PathBuf,
    operation: F,
) -> BackendResult<T>
where
    T: Send + 'static,
    F: FnOnce(vibex_config_switch::PluginConfigService) -> vibex_core::VibexResult<T>
        + Send
        + 'static,
{
    tokio::task::spawn_blocking(move || {
        let service = vibex_config_switch::PluginConfigService::new(home_dir, db_path);
        operation(service)
    })
    .await
    .map_err(|error| {
        BackendError::failed(
            "plugin_service_task_failed",
            format!("the plugin service task did not complete: {error}"),
        )
    })?
    .map_err(Into::into)
}

#[cfg(test)]
fn plugin_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

impl crate::PluginBackend for NativeBackend {
    fn list_installed_plugins(&self) -> BackendFuture<'_, vibex_core::PluginInstalledListResponse> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, |service| {
                service.list_installed_plugins()
            })
            .await
        })
    }

    fn get_plugin_detail(
        &self,
        request: vibex_core::PluginDetailRequest,
    ) -> BackendFuture<'_, vibex_core::PluginDetailResponse> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.get_plugin_detail(&request.plugin_id)
            })
            .await
        })
    }

    fn set_plugin_enabled(
        &self,
        request: MutationRequest<vibex_core::PluginSetEnabledRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_plugin_enabled(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn set_plugin_settings(
        &self,
        request: MutationRequest<vibex_core::PluginSettingsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let plugin_id = request.payload.plugin_id.clone();
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_plugin_settings(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::SettingsChanged { plugin_id },
            );
            Ok(result)
        })
    }

    fn set_plugin_secret(
        &self,
        request: MutationRequest<vibex_core::PluginSecretSetRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginSecretStatus> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let plugin_id = request.payload.plugin_id.clone();
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_plugin_secret(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::SettingsChanged { plugin_id },
            );
            Ok(result)
        })
    }

    fn set_plugin_permissions(
        &self,
        request: MutationRequest<vibex_core::PluginPermissionsUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_plugin_permissions(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn set_plugin_auto_update(
        &self,
        request: MutationRequest<vibex_core::PluginAutoUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_plugin_auto_update(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn set_plugin_tools_exposed(
        &self,
        request: MutationRequest<vibex_core::PluginToolsExposedRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_plugin_tools_exposed(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn mark_plugins_kept(
        &self,
        request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.mark_plugins_kept(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(())
        })
    }

    fn batch_disable_plugins(
        &self,
        request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginBatchResult> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.batch_disable_plugins(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn batch_uninstall_plugins(
        &self,
        request: MutationRequest<vibex_core::PluginBatchIdsRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginBatchResult> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.batch_uninstall_plugins(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn search_plugin_market(
        &self,
        request: vibex_core::PluginMarketSearchRequest,
    ) -> BackendFuture<'_, vibex_core::PluginMarketSearchResponse> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.search_plugin_market(request)
            })
            .await
        })
    }

    fn get_plugin_market_detail(
        &self,
        request: vibex_core::PluginMarketDetailRequest,
    ) -> BackendFuture<'_, vibex_core::PluginMarketDetail> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.get_plugin_market_detail(request)
            })
            .await
        })
    }

    fn get_plugin_market_icon(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, MarketIcon> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.get_plugin_market_icon(&plugin_id)
            })
            .await
        })
    }

    fn inspect_plugin_install(
        &self,
        request: vibex_core::PluginInstallInspectRequest,
    ) -> BackendFuture<'_, vibex_core::PluginInstallPlan> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.inspect_plugin_install(request)
            })
            .await
        })
    }

    fn install_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginInstallRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let idempotency_key = request.idempotency_key;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.install_plugin(payload, idempotency_key.as_deref())
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn check_plugin_updates(&self) -> BackendFuture<'_, vibex_core::PluginUpdateCheckResponse> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            let result = run_plugin_service_blocking(home_dir, db_path, |service| {
                service.check_plugin_updates()
            })
            .await?;
            if !result.blocked_by_advisory.is_empty() {
                runtime.publish_remote_plugin_changed(
                    &vibex_core::RemotePluginChangedEvent::CatalogChanged,
                );
            }
            Ok(result)
        })
    }

    fn update_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let idempotency_key = request.idempotency_key;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.update_plugin(payload, idempotency_key.as_deref())
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn switch_plugin_version(
        &self,
        request: MutationRequest<vibex_core::PluginSwitchVersionRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let idempotency_key = request.idempotency_key;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.switch_plugin_version(payload, idempotency_key.as_deref())
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn pin_plugin_version(
        &self,
        request: MutationRequest<vibex_core::PluginPinVersionRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.pin_plugin_version(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn uninstall_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginUninstallRequest>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.uninstall_plugin(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(())
        })
    }

    fn check_local_plugin(
        &self,
        request: vibex_core::PluginLocalCheckRequest,
    ) -> BackendFuture<'_, vibex_core::PluginCheckReport> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.check_local_plugin(std::path::Path::new(&request.directory))
            })
            .await
        })
    }

    fn attach_local_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginLocalAttachRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.attach_local_plugin(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn preview_plugin_theme(
        &self,
        request: vibex_core::PluginThemePreviewRequest,
    ) -> BackendFuture<'_, vibex_core::PluginThemePreviewPayload> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.preview_plugin_theme(request)
            })
            .await
        })
    }

    fn get_publisher_account(
        &self,
    ) -> BackendFuture<'_, Option<vibex_core::PluginPublisherAccount>> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, |service| {
                service.get_publisher_account()
            })
            .await
        })
    }

    fn start_publisher_device_auth(
        &self,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthChallenge> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, |service| {
                service.start_publisher_device_auth()
            })
            .await
        })
    }

    fn poll_publisher_device_auth(
        &self,
        request: vibex_core::PluginPublisherDeviceAuthPollRequest,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthStatus> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.poll_publisher_device_auth(request)
            })
            .await
        })
    }

    fn sign_out_publisher(&self, _request: MutationRequest<()>) -> BackendFuture<'_, ()> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, |service| service.sign_out_publisher())
                .await
        })
    }

    fn list_my_published_plugins(&self) -> BackendFuture<'_, vibex_core::PublishedPluginsResponse> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, |service| {
                service.list_published_plugins_full()
            })
            .await
        })
    }

    fn publish_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginPublishRequest>,
    ) -> BackendFuture<'_, vibex_core::PublishedPluginVersion> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        let idem = request.idempotency_key.clone();
        let payload = request.payload;
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.publish_plugin(payload, idem.as_deref())
            })
            .await
        })
    }

    fn set_published_visibility(
        &self,
        request: MutationRequest<vibex_core::PluginVisibilityRequest>,
    ) -> BackendFuture<'_, vibex_core::PublishedPluginSummary> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        let payload = request.payload;
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.set_published_visibility(payload)
            })
            .await
        })
    }

    fn withdraw_published_version(
        &self,
        request: MutationRequest<vibex_core::PluginWithdrawVersionRequest>,
    ) -> BackendFuture<'_, ()> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        let payload = request.payload;
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.withdraw_published_version(payload)
            })
            .await
        })
    }

    fn fetch_plugin_ui_bundle(
        &self,
        request: vibex_core::PluginUiBundleRequest,
    ) -> BackendFuture<'_, vibex_core::PluginUiBundleBytes> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.fetch_plugin_ui_bundle(request)
            })
            .await
        })
    }

    fn scaffold_plugin(
        &self,
        request: MutationRequest<vibex_core::PluginScaffoldRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginScaffoldResult> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                let scaffolded = service.scaffold_plugin(payload)?;
                let approved_permissions: Vec<String> = scaffolded
                    .manifest
                    .capabilities
                    .canonical_keys()
                    .into_iter()
                    .collect();
                service.attach_local_plugin(vibex_core::PluginLocalAttachRequest {
                    directory: scaffolded.directory.clone(),
                    created_by_session_id: None,
                    approved_permissions,
                })?;
                Ok(scaffolded)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn install_plugin_archive_bytes(
        &self,
        request: MutationRequest<vibex_core::PluginInstallArchiveBytesRequest>,
    ) -> BackendFuture<'_, vibex_core::InstalledPlugin> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let idempotency_key = request.idempotency_key;
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.install_plugin_archive_bytes(payload, idempotency_key.as_deref())
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::CatalogChanged,
            );
            Ok(result)
        })
    }

    fn list_enabled_plugin_themes(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::PluginEnabledThemePayload>> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, |service| {
                service.list_enabled_plugin_theme_payloads()
            })
            .await
        })
    }

    fn get_plugin_oauth_status(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthStatus> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.plugin_oauth_status(&plugin_id)
            })
            .await
        })
    }

    fn prepare_plugin_oauth_connect(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthConnectParams> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.prepare_plugin_oauth_connect(&plugin_id)
            })
            .await
        })
    }

    fn exchange_plugin_oauth_code(
        &self,
        request: MutationRequest<vibex_core::PluginOAuthCodeExchangeRequest>,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthStatus> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let plugin_id = request.payload.plugin_id.clone();
            let payload = request.payload;
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.exchange_plugin_oauth_code(payload)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::SettingsChanged { plugin_id },
            );
            Ok(result)
        })
    }

    fn connect_plugin_oauth_client_credentials(
        &self,
        request: MutationRequest<vibex_core::PluginId>,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthStatus> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let plugin_id = request.payload;
            let plugin_id_for_event = plugin_id.clone();
            let result = run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.connect_plugin_oauth_client_credentials(&plugin_id)
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::SettingsChanged {
                    plugin_id: plugin_id_for_event,
                },
            );
            Ok(result)
        })
    }

    fn start_plugin_oauth_device_flow(
        &self,
        plugin_id: vibex_core::PluginId,
    ) -> BackendFuture<'_, vibex_core::PluginOAuthDeviceAuthStart> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.start_plugin_oauth_device_flow(&plugin_id)
            })
            .await
        })
    }

    fn poll_plugin_oauth_device_flow(
        &self,
        device_code_id: String,
    ) -> BackendFuture<'_, vibex_core::PluginPublisherDeviceAuthStatus> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.poll_plugin_oauth_device_flow(&device_code_id)
            })
            .await
        })
    }

    fn clear_plugin_oauth_tokens(
        &self,
        request: MutationRequest<vibex_core::PluginId>,
    ) -> BackendFuture<'_, ()> {
        let runtime = self.runtime.clone();
        let home_dir = runtime.config().home_dir.clone();
        let db_path = runtime.config().database_path.clone();
        Box::pin(async move {
            request.validate()?;
            let plugin_id = request.payload;
            let plugin_id_for_event = plugin_id.clone();
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.clear_plugin_oauth_tokens(&plugin_id).map(|_| ())
            })
            .await?;
            runtime.publish_remote_plugin_changed(
                &vibex_core::RemotePluginChangedEvent::SettingsChanged {
                    plugin_id: plugin_id_for_event,
                },
            );
            Ok(())
        })
    }

    fn proxy_plugin_http_request(
        &self,
        request: vibex_core::PluginProxyHttpRequest,
    ) -> BackendFuture<'_, vibex_core::PluginProxyHttpResponse> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.proxy_plugin_http_request(request)
            })
            .await
        })
    }

    fn plugin_kv_get(
        &self,
        request: vibex_core::PluginKvGetRequest,
    ) -> BackendFuture<'_, serde_json::Value> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.plugin_kv_get(request)
            })
            .await
        })
    }

    fn plugin_kv_set(
        &self,
        request: MutationRequest<vibex_core::PluginKvSetRequest>,
    ) -> BackendFuture<'_, ()> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.plugin_kv_set(request.payload)
            })
            .await
        })
    }

    fn plugin_kv_delete(
        &self,
        request: MutationRequest<vibex_core::PluginKvDeleteRequest>,
    ) -> BackendFuture<'_, bool> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.plugin_kv_delete(request.payload)
            })
            .await
        })
    }

    fn plugin_kv_list(
        &self,
        request: vibex_core::PluginKvListRequest,
    ) -> BackendFuture<'_, vibex_core::PluginKvListResponse> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.plugin_kv_list(request)
            })
            .await
        })
    }

    fn touch_plugin_last_used(&self, plugin_id: vibex_core::PluginId) -> BackendFuture<'_, bool> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.touch_plugin_last_used_throttled(&plugin_id)
            })
            .await
        })
    }

    fn call_plugin_own_mcp_tool(
        &self,
        request: vibex_core::PluginCallOwnMcpToolRequest,
    ) -> BackendFuture<'_, serde_json::Value> {
        let home_dir = self.runtime.config().home_dir.clone();
        let db_path = self.runtime.config().database_path.clone();
        Box::pin(async move {
            run_plugin_service_blocking(home_dir, db_path, move |service| {
                service.call_plugin_own_mcp_tool(request)
            })
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_native_capabilities_match_implemented_domain_traits() {
        let snapshot = BackendCapabilitySnapshot::desktop_native_v1();
        assert_eq!(snapshot.revision, 1);
        assert!(!snapshot.agent.operations.is_empty());
        assert!(!snapshot.workspace.operations.is_empty());
        assert!(!snapshot.file.operations.is_empty());
        assert!(!snapshot.git.operations.is_empty());
        assert!(!snapshot.terminal.operations.is_empty());
        assert!(!snapshot.management.operations.is_empty());
        assert!(!snapshot.device.operations.is_empty());
    }

    #[test]
    fn terminal_frame_subscription_requires_reset_for_eviction_drop_or_runtime_rewind() {
        assert!(terminal_frame_reset_required(4, 8, Some(6), 0, 0));
        assert!(terminal_frame_reset_required(4, 8, Some(4), 2, 1));
        assert!(terminal_frame_reset_required(9, 4, Some(1), 0, 0));
        assert!(!terminal_frame_reset_required(4, 8, Some(4), 1, 1));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn provider_draft_model_fetch_succeeds_inside_tokio_runtime() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener");
        let addr = listener.local_addr().expect("loopback addr");
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = r#"{"data":[{"id":"demo-model"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let root = tempfile::tempdir().expect("temp runtime home");
        let runtime = DesktopRuntime::start(
            vibex_desktop_runtime::DesktopRuntimeConfig::isolated_test(root.path()),
        )
        .await
        .expect("isolated runtime starts");
        let backend = NativeBackend::new(runtime);

        let response = backend
            .fetch_agent_model_provider_draft_models(AgentModelProviderDraftFetchModelsRequest {
                agent_id: AgentId::from(vibex_core::ProviderKind::Codex),
                base_url: format!("http://{addr}/v1"),
                api_key: "sk-test-token".to_string(),
                configured_models: Vec::new(),
                provider_options: None,
            })
            .await
            .expect("draft model fetch should run off async worker without panicking");

        assert!(
            response.models.iter().any(|model| model.id == "demo-model"),
            "expected demo-model in {:?}",
            response.models
        );
        let _ = server.join();
    }

    #[tokio::test]
    async fn native_bot_backend_round_trips_live_copilot_commands_and_events() {
        use crate::BotBackend as _;

        let root = tempfile::tempdir().expect("temp runtime home");
        let runtime = DesktopRuntime::start(
            vibex_desktop_runtime::DesktopRuntimeConfig::isolated_test(root.path()),
        )
        .await
        .expect("isolated runtime starts");
        let backend = NativeBackend::new(runtime);

        let bot = backend
            .create_bot(vibex_core::CreateBotRequest {
                name: "Pilot".to_string(),
                description: Some("Live co-pilot test bot".to_string()),
                template_id: None,
                avatar: None,
                reply_style: None,
                soul: Some("Concise and helpful.".to_string()),
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot");

        let caps = backend
            .probe_bot_live_capabilities()
            .await
            .expect("probe capabilities");
        assert!(caps.cua_driver_version.is_none() || caps.cua_driver_version.is_some());
        assert!(backend.get_bot_live_snapshot().await.unwrap().is_none());

        let mut sub = backend
            .subscribe_bot_live_events()
            .expect("subscribe bot live events");

        let started = backend
            .start_bot_live_copilot(vibex_core::StartBotLiveCoPilotRequest {
                bot_id: bot.id.clone(),
                mode: Some(vibex_core::BotLiveCoPilotMode::CoOp),
                capture_scope: None,
                backend: Some(vibex_core::BotLiveBackendSelection::NativeRealtime {
                    protocol: "mock".to_string(),
                    provider_profile_id: None,
                    endpoint_url: None,
                    model: "mock-live".to_string(),
                }),
                idle_timeout_secs: None,
                speak_replies: None,
                pointer_copilot_enabled: None,
                force_handover: false,
            })
            .await
            .expect("start mock live co-pilot");
        assert_eq!(started.bot_id, bot.id);
        assert_eq!(started.phase, vibex_core::BotLiveCoPilotPhase::Listening);

        let first_ev = tokio::time::timeout(std::time::Duration::from_secs(2), sub.next())
            .await
            .expect("event timely")
            .expect("event ok")
            .expect("event present");
        assert_eq!(first_ev.session_id, started.session_id);

        let muted = backend.set_bot_live_muted(true).await.expect("mute");
        assert!(muted.muted);

        let guide = backend
            .set_bot_live_mode(vibex_core::BotLiveCoPilotMode::Guide)
            .await
            .expect("set guide mode");
        assert_eq!(guide.mode, vibex_core::BotLiveCoPilotMode::Guide);
        assert_eq!(guide.phase, vibex_core::BotLiveCoPilotPhase::Guide);

        let paused = backend.pause_bot_live_copilot().await.expect("pause");
        assert_eq!(paused.phase, vibex_core::BotLiveCoPilotPhase::Paused);

        let resumed = backend.resume_bot_live_copilot().await.expect("resume");
        assert_eq!(resumed.phase, vibex_core::BotLiveCoPilotPhase::Guide);

        let circled = backend
            .ingest_bot_live_circle_region(vibex_core::ComputerRect {
                x: 40.0,
                y: 50.0,
                width: 120.0,
                height: 60.0,
            })
            .await
            .expect("circle region");
        assert_eq!(
            circled.gesture,
            vibex_core::BotLivePointerGesture::CircleRegion
        );
        assert!(circled.bounds.is_some());

        let scoped = backend
            .set_bot_live_capture_scope(vibex_core::BotLiveCaptureScope::Display)
            .await
            .expect("set capture scope");
        assert_eq!(
            scoped.capture_scope,
            vibex_core::BotLiveCaptureScope::Display
        );

        let demo_mode = backend
            .set_bot_live_mode(vibex_core::BotLiveCoPilotMode::Demonstrate)
            .await
            .expect("enter demonstrate mode");
        assert!(demo_mode.demo_recording.is_some());

        let _ = backend
            .ingest_bot_live_circle_region(vibex_core::ComputerRect {
                x: 10.0,
                y: 20.0,
                width: 80.0,
                height: 40.0,
            })
            .await
            .expect("record demo circle step");
        let saved_demo = backend
            .save_bot_live_demo(Some("live-demo".to_string()))
            .await
            .expect("save demo to memory");
        assert!(
            saved_demo
                .demo_recording
                .as_ref()
                .and_then(|r| r.saved_memory_journal_id.as_ref())
                .is_some()
        );
        let cleared_demo = backend.clear_bot_live_demo().await.expect("clear demo");
        assert!(
            cleared_demo
                .demo_recording
                .as_ref()
                .is_some_and(|r| r.steps.is_empty())
        );

        backend
            .send_bot_live_text("Hello pilot".to_string())
            .await
            .expect("send text");

        let summary = backend
            .stop_bot_live_copilot(Some("test_done".to_string()))
            .await
            .expect("stop")
            .expect("summary returned");
        assert_eq!(summary.end_reason, "test_done");
        assert!(backend.get_bot_live_snapshot().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn native_plugin_backend_round_trips_persisted_state() {
        let root = tempfile::tempdir().expect("temp runtime home");
        let runtime = DesktopRuntime::start(
            vibex_desktop_runtime::DesktopRuntimeConfig::isolated_test(root.path()),
        )
        .await
        .expect("isolated runtime starts");
        let backend = Arc::new(NativeBackend::new(runtime));
        let facade = backend.facade();
        let db_path = backend.runtime().config().database_path.clone();

        let plugin_id = vibex_core::PluginId::parse("acme.midnight-theme").expect("valid id");
        let stale_ts = plugin_now_ms() - vibex_core::PLUGIN_IDLE_SUGGESTION_MS - 10_000;
        let manifest = vibex_core::PluginManifest {
            schema_version: vibex_core::PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: None,
            id: plugin_id.clone(),
            slug: "midnight-theme".to_owned(),
            name: "Midnight Theme".to_owned(),
            name_locales: std::collections::BTreeMap::new(),
            version: "1.0.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: None,
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "High-contrast dark theme pack".to_owned(),
            description_locales: std::collections::BTreeMap::new(),
            readme_locales: std::collections::BTreeMap::new(),
            screenshots: Vec::new(),
            category: vibex_core::PluginCategory::Theme,
            tags: vec!["theme".to_owned()],
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: None,
            repository: None,
            contributes: vibex_core::PluginContributes::default(),
            capabilities: vibex_core::PluginCapabilities::default(),
        };
        let record = vibex_core::InstalledPlugin {
            plugin_id: plugin_id.clone(),
            slug: "midnight-theme".to_owned(),
            display_name: "Midnight Theme".to_owned(),
            source_kind: vibex_core::PluginSourceKind::Marketplace,
            trust_tier: vibex_core::PluginTrustTier::Verified,
            category: vibex_core::PluginCategory::Theme,
            lifecycle_state: vibex_core::PluginLifecycleState::Enabled,
            installed_version: "1.0.0".to_owned(),
            pinned_version: None,
            auto_update_policy: vibex_core::PluginAutoUpdatePolicy::Default,
            expose_tools_to_agents: false,
            idle_keep_forever: false,
            source_uri: Some("https://github.com/acme/vibex-plugin-midnight-theme".to_owned()),
            created_by_session_id: None,
            active_content_sha256: "a".repeat(64),
            manifest,
            last_used_at_ms: Some(stale_ts),
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: stale_ts,
            updated_at_ms: stale_ts,
        };
        {
            let conn = vibex_db::open_database(&db_path).expect("open db");
            vibex_db::PluginRepository::upsert_plugin(&conn, &record).expect("seed plugin");
        }

        let listed = facade
            .plugin()
            .list_installed_plugins()
            .await
            .expect("list plugins");
        assert_eq!(listed.plugins.len(), 1);
        assert_eq!(listed.idle_plugin_ids, vec![plugin_id.clone()]);

        facade
            .plugin()
            .mark_plugins_kept(MutationRequest::new(vibex_core::PluginBatchIdsRequest {
                plugin_ids: vec![plugin_id.clone()],
            }))
            .await
            .expect("mark kept");
        let after_keep = facade
            .plugin()
            .list_installed_plugins()
            .await
            .expect("list after keep");
        assert!(after_keep.idle_plugin_ids.is_empty());

        let pinned = facade
            .plugin()
            .pin_plugin_version(MutationRequest::new(vibex_core::PluginPinVersionRequest {
                plugin_id: plugin_id.clone(),
                pinned_version: Some("1.0.0".to_owned()),
            }))
            .await
            .expect("pin version");
        assert_eq!(pinned.pinned_version.as_deref(), Some("1.0.0"));

        let mut settings = std::collections::BTreeMap::new();
        settings.insert("accentMode".to_owned(), serde_json::json!("vivid"));
        facade
            .plugin()
            .set_plugin_settings(MutationRequest::new(
                vibex_core::PluginSettingsUpdateRequest {
                    plugin_id: plugin_id.clone(),
                    values: settings,
                },
            ))
            .await
            .expect("save settings");

        let detail = facade
            .plugin()
            .get_plugin_detail(vibex_core::PluginDetailRequest {
                plugin_id: plugin_id.clone(),
            })
            .await
            .expect("load detail");
        assert_eq!(detail.settings.len(), 1);
        assert_eq!(detail.settings[0].setting_key, "accentMode");

        // Security advisory quarantine cannot be bypassed via set_plugin_enabled.
        {
            let conn = vibex_db::open_database(&db_path).expect("open db");
            vibex_db::PluginRepository::set_lifecycle_state(
                &conn,
                &plugin_id,
                vibex_core::PluginLifecycleState::DisabledByAdvisory,
                Some("plugin_blocked_by_advisory"),
                Some("revoked"),
                plugin_now_ms(),
            )
            .expect("quarantine plugin");
        }
        let blocked_err = facade
            .plugin()
            .set_plugin_enabled(MutationRequest::new(vibex_core::PluginSetEnabledRequest {
                plugin_id: plugin_id.clone(),
                enabled: true,
            }))
            .await
            .expect_err("advisory-blocked plugin cannot be enabled");
        assert_eq!(blocked_err.code, "plugin_blocked_by_advisory");

        facade
            .plugin()
            .uninstall_plugin(MutationRequest::new(vibex_core::PluginUninstallRequest {
                plugin_id: plugin_id.clone(),
                purge_settings: true,
            }))
            .await
            .expect("uninstall plugin");
        let final_list = facade
            .plugin()
            .list_installed_plugins()
            .await
            .expect("list after uninstall");
        assert!(final_list.plugins.is_empty());
    }

    #[test]
    fn temporary_session_root_prefers_private_roots_and_preserves_shape() {
        let base = tempfile::tempdir().expect("tempdir");
        let vibex_home = base.path().join("vibex-home");
        let tmpdir = base.path().join("user-tmp");
        let home = base.path().join("user-home");
        let fallback = base.path().join("fallback-tmp");
        std::fs::create_dir_all(&vibex_home).unwrap();
        std::fs::create_dir_all(&tmpdir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&fallback).unwrap();

        // 1. VIBEX_HOME -> <VIBEX_HOME>/tmp/vibex/sessions
        let resolved_vh = temporary_session_root_from(
            Some(vibex_home.as_os_str().to_os_string()),
            Some(tmpdir.as_os_str().to_os_string()),
            Some(home.as_os_str().to_os_string()),
            fallback.clone(),
        )
        .unwrap();
        let vh_path = std::path::Path::new(&resolved_vh);
        assert!(vibex_core::workspace::is_temporary_session_root(vh_path));
        assert!(
            vh_path.starts_with(
                vibex_core::workspace::simplify_windows_verbatim_path(
                    vibex_home.canonicalize().unwrap()
                )
                .join("tmp")
            )
        );

        // 2. TMPDIR -> <TMPDIR>/vibex-<uid>/vibex/sessions on Unix
        let resolved_tmp = temporary_session_root_from(
            None,
            Some(tmpdir.as_os_str().to_os_string()),
            Some(home.as_os_str().to_os_string()),
            fallback.clone(),
        )
        .unwrap();
        let tmp_path = std::path::Path::new(&resolved_tmp);
        assert!(vibex_core::workspace::is_temporary_session_root(tmp_path));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let euid = current_euid();
            let user_base = tmpdir.join(format!("vibex-{euid}"));
            assert!(tmp_path.starts_with(user_base.canonicalize().unwrap()));
            for dir in [
                &user_base,
                &user_base.join("vibex"),
                &user_base.join("vibex").join("sessions"),
            ] {
                let mode = std::fs::symlink_metadata(dir).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o700, "expected 0700 on {}", dir.display());
            }
        }

        // 3. HOME (existing dir) -> <HOME>/.vibex/tmp/vibex/sessions
        let resolved_home = temporary_session_root_from(
            None,
            None,
            Some(home.as_os_str().to_os_string()),
            fallback.clone(),
        )
        .unwrap();
        let home_path = std::path::Path::new(&resolved_home);
        assert!(vibex_core::workspace::is_temporary_session_root(home_path));
        assert!(
            home_path.starts_with(
                vibex_core::workspace::simplify_windows_verbatim_path(home.canonicalize().unwrap())
                    .join(".vibex")
                    .join("tmp")
            )
        );

        // 4. Fallback when HOME is absent or missing -> <fallback>/vibex-<uid>/vibex/sessions
        let missing_home = base.path().join("does-not-exist");
        let resolved_fallback = temporary_session_root_from(
            None,
            None,
            Some(missing_home.as_os_str().to_os_string()),
            fallback.clone(),
        )
        .unwrap();
        let fallback_path = std::path::Path::new(&resolved_fallback);
        assert!(vibex_core::workspace::is_temporary_session_root(
            fallback_path
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let user_base = fallback.join(format!("vibex-{}", current_euid()));
            assert!(fallback_path.starts_with(user_base.canonicalize().unwrap()));
            assert_eq!(
                std::fs::symlink_metadata(&user_base)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::symlink_metadata(fallback_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        // 5. On Unix, symlinked user base or symlinked "vibex" parent is rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let outside = base.path().join("outside");
            std::fs::create_dir_all(&outside).unwrap();

            let sym_tmp = base.path().join("sym-tmp");
            std::fs::create_dir_all(&sym_tmp).unwrap();
            symlink(&outside, sym_tmp.join(format!("vibex-{}", current_euid()))).unwrap();
            let err = temporary_session_root_from(
                None,
                Some(sym_tmp.as_os_str().to_os_string()),
                None,
                fallback.clone(),
            )
            .unwrap_err();
            assert_eq!(err.code, "temporary_workspace_create_failed");

            let sym_vh = base.path().join("sym-vh");
            std::fs::create_dir_all(sym_vh.join("tmp")).unwrap();
            symlink(&outside, sym_vh.join("tmp").join("vibex")).unwrap();
            let err = temporary_session_root_from(
                Some(sym_vh.as_os_str().to_os_string()),
                None,
                None,
                fallback,
            )
            .unwrap_err();
            assert_eq!(err.code, "temporary_workspace_create_failed");
        }
    }
}
