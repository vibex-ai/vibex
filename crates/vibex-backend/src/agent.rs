use vibex_core::{
    AgentAuthCallbackForwardRequest, AgentAuthCallbackForwardResponse, AgentAuthCatalog,
    AgentAuthContext, AgentAuthContextAuthenticateRequest, AgentAuthContextAuthenticateResult,
    AgentAuthContextCancelAuthenticationRequest, AgentAuthContextId, AgentAuthContextLogoutPreview,
    AgentAuthContextLogoutRequest, AgentAuthContextMutationResult,
    AgentAuthContextRefreshModelsRequest, AgentAuthContextVerifyRequest,
    AgentAuthEnvironmentUpdateRequest, AgentAuthenticateRequest, AgentAuthenticateResult,
    AgentAuthenticationCancelRequest, AgentAuthenticationOperation, AgentAuthenticationOperationId,
    AgentCommandDiscoverRequest, AgentCommandDiscovery, AgentCommandExecuteRequest,
    AgentCommandExecuteResult, AgentId, AgentLogoutRequest, AgentNotificationIntent,
    AgentRuntimeOptionProbeRequest, AgentRuntimeOptionProbeResult, AgentSession,
    AgentSessionRuntimeSelectionEvent, AgentSessionRuntimeSelectionState,
    AgentSessionTurnTokenUsage, AgentSubscriptionQuota, AgentSubscriptionQuotaList,
    AgentTimelineDisplaySettings, AgentTokenUsage, AgentUsageStatistics,
    AgentUsageStatisticsRequest, CancelAgentSessionRuntimeSwitchRequest, ContinueAgentTurnRequest,
    CreateAgentSessionRequest, DismissUiSurfaceRequest, FetchTimelineItemRequest,
    FetchTimelineRequest, FetchTurnIndexRequest, ForkAgentSessionRequest,
    GetMessageSubmissionRequest, McpAppBridgeRequest, McpAppBridgeResponse,
    MessageSubmissionLiveEvent, MessageSubmissionState, ProviderConfiguredModel, ProviderProfile,
    ReadUiSurfaceHtmlRequest, ReadUiSurfaceHtmlResponse, ReadUiSurfaceSnapshotRequest,
    ReadUiSurfaceSnapshotResponse, RemoteDeepLinkResolution, RenameAgentSessionRequest,
    ReplaceUserMessagePayload, ResolveElicitationRequest, ResolvePermissionRequest,
    RuntimeSessionEvent, SendAgentMessageRequest, SessionCloneBundle, SessionCloneExportRequest,
    SessionCloneImportRequest, SessionCloneImportResult, SessionRuntimeOptionCatalog,
    SetDesiredAgentSessionRuntimeRequest, SetUiSurfacePinnedRequest, SteerAgentMessageRequest,
    SteerAgentMessageResult, SubmitUiSurfaceRequest, TimelineItem, TimelineLiveEvent, TimelinePage,
    TimelineTurnIndex, VibexSessionId,
};

use crate::{BackendBound, BackendFuture, BackendResult, MutationRequest};

/// Identifies the Agent-owned model catalogue to discover.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelOwnedCatalogRequest {
    pub agent_id: AgentId,
    pub provider_profile_id: vibex_core::ProviderProfileId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendEventStream {
    Timeline,
    Runtime,
    RuntimeSelection,
    Usage,
    Fanout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendProjection {
    Files,
    Git,
    Sidebar,
    Management,
    Usage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendRefetch {
    pub session_id: Option<VibexSessionId>,
    pub timeline: bool,
    pub runtime: bool,
    pub runtime_selection: bool,
    pub projection: Option<BackendProjection>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum BackendEvent {
    Timeline(TimelineLiveEvent),
    SessionUpdated(AgentSession),
    /// Sessions a committed deletion removed, as the ids a client drops.
    ///
    /// A deletion deletes the row rather than updating it, so there is no
    /// snapshot to carry the change: the ids are the whole account of it.
    SessionsRemoved(Vec<vibex_core::VibexSessionId>),
    /// A session whose running turn was explicitly interrupted.
    SessionInterrupted(vibex_core::VibexSessionId),
    /// A durable message submission queued before dispatch or settled.
    MessageSubmission(MessageSubmissionLiveEvent),
    Notification(AgentNotificationIntent),
    Runtime(RuntimeSessionEvent),
    RuntimeSelection(AgentSessionRuntimeSelectionEvent),
    /// The authoritative runtime renamed itself. Every client of that runtime
    /// renders the new name, so the payload carries it rather than making each
    /// client reconnect to learn it.
    RuntimeRenamed(vibex_core::RemoteRuntimeRenamed),
    /// The runtime renamed this client's own device. Only the device whose id
    /// matches acts on it.
    DeviceRenamed(vibex_core::RemoteDeviceRenamed),
    ProjectionInvalidated(BackendProjection),
    /// Authoritative plugin state changed (catalog, lifecycle, permissions, or
    /// settings/secrets) on the connected runtime.
    PluginsChanged(vibex_core::RemotePluginChangedEvent),
    /// One gateway request began, produced its first token, or ended.
    ///
    /// This carries in-progress state, unlike every other event here: the
    /// route graph draws a request while it runs.
    ModelGateway(vibex_core::GatewayEvent),
    /// Authoritative subscription quota snapshot pushed for an Agent.
    AgentQuotaUpdated(Box<vibex_core::AgentSubscriptionQuota>),
    /// Deduplicated 90%/100%/reset quota threshold notice for an Agent window.
    AgentQuotaLimitNotice(vibex_core::AgentQuotaLimitNotice),
    Lagged {
        stream: BackendEventStream,
        skipped: u64,
        refetch: BackendRefetch,
        observed_live: bool,
    },
    Disconnected,
}

/// The root-session catalogue after one [`AgentBackend::sync_session_catalog`].
///
/// `sessions` is always the whole catalogue, exactly what `list_sessions(false)`
/// would return, so a caller can install it as it installs a listing. The flags
/// say which neighbouring projections the change behind it touched, so a caller
/// re-reads only those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCatalogSync {
    pub sessions: Vec<AgentSession>,
    /// The rows came from a whole-catalogue read rather than a delta.
    pub full: bool,
    /// Session rows changed (or left) since the previous sync.
    pub sessions_changed: bool,
    /// The sidebar organisation changed; re-read it.
    pub sidebar_changed: bool,
    /// Projects or workspaces changed; re-read them.
    pub workspaces_changed: bool,
    /// Passed to [`AgentBackend::commit_session_catalog`] once the caller has
    /// installed the rows and every projection flagged above. Until then the
    /// backend does not trust the revision it read: the next sync reads whole
    /// and no event is held back, so a failed, cancelled, or superseded caller
    /// cannot leave a projection stale. `None` has nothing to commit.
    pub commit_token: Option<u64>,
}

impl SessionCatalogSync {
    /// A whole-catalogue read that says nothing about what changed, so every
    /// neighbouring projection has to be re-read too: the answer of a backend
    /// without catalogue revisions.
    pub fn full(sessions: Vec<AgentSession>) -> Self {
        Self {
            sessions,
            full: true,
            sessions_changed: true,
            sidebar_changed: true,
            workspaces_changed: true,
            commit_token: None,
        }
    }
}

/// A committed root-session catalogue and the position it is current at, as a
/// client keeps it across restarts so its first sync after a cold start is a
/// delta (`catalog_delta_v1`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCatalogSnapshot {
    pub catalog_epoch: u64,
    pub revision: u64,
    pub sessions: Vec<AgentSession>,
}

pub trait BackendEventSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<BackendEvent>>;
}

pub trait AgentBackend: BackendBound {
    fn team_snapshot(
        &self,
        _request: vibex_core::TeamSnapshotRequest,
    ) -> BackendFuture<'_, vibex_core::TeamSnapshot> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Team views are unavailable on this backend",
            ))
        })
    }

    fn session_tree(
        &self,
        _request: vibex_core::SessionTreeRequest,
    ) -> BackendFuture<'_, vibex_core::SessionTreePage> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Session trees are unavailable on this backend",
            ))
        })
    }

    fn send_message_with_mentions(
        &self,
        request: MutationRequest<vibex_core::HumanAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        if request.payload.mentions.is_empty() {
            return self.send_message(MutationRequest {
                request_id: request.request_id,
                idempotency_key: request.idempotency_key,
                expected_revision: request.expected_revision,
                payload: request.payload.message,
            });
        }
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Selected references are unavailable on this backend",
            ))
        })
    }

    fn set_session_access(
        &self,
        _request: MutationRequest<vibex_core::SessionAccessRequest>,
    ) -> BackendFuture<'_, vibex_core::SessionAccessResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Session access changes are unavailable on this backend",
            ))
        })
    }

    /// Pauses, resumes, or clears the goal the session is working toward.
    ///
    /// A backend that does not carry goal control says so rather than
    /// pretending the call happened: the goal surface belongs to the provider,
    /// and not every one of them exposes it.
    fn control_goal(
        &self,
        _request: MutationRequest<vibex_core::AgentGoalControlRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentGoalControlResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_goal_control_unavailable",
                "Goal control is unavailable on this backend",
            ))
        })
    }

    fn delegate_session(
        &self,
        _request: MutationRequest<vibex_core::HumanDelegationRequest>,
    ) -> BackendFuture<'_, vibex_core::HumanDelegationResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Delegation is unavailable on this backend",
            ))
        })
    }

    fn control_team_task(
        &self,
        _request: MutationRequest<vibex_core::TeamTaskControlRequest>,
    ) -> BackendFuture<'_, vibex_core::DelegationTaskView> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Task controls are unavailable on this backend",
            ))
        })
    }

    fn present_team(
        &self,
        _request: MutationRequest<vibex_core::TeamPresentationRequest>,
    ) -> BackendFuture<'_, vibex_core::PresentationOutcome> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Team presentation is unavailable on this backend",
            ))
        })
    }

    fn acknowledge_team_events(
        &self,
        _request: MutationRequest<vibex_core::TeamAcknowledgeRequest>,
    ) -> BackendFuture<'_, usize> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_team_unavailable",
                "Team inbox acknowledgement is unavailable on this backend",
            ))
        })
    }

    fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>>;

    /// Lists top-level conversations. Owned children are loaded through the
    /// session tree, Team projection, or an explicit session read.
    fn list_sessions(&self, include_archived: bool) -> BackendFuture<'_, Vec<AgentSession>>;

    /// Whether [`Self::sync_session_catalog`] can answer with a delta, so a
    /// caller can read the catalogue first and the projections it touched
    /// after, instead of everything at once.
    fn session_catalog_delta(&self) -> bool {
        false
    }

    /// Brings the root-session catalogue up to date.
    ///
    /// A backend that tracks catalogue revisions reads only what changed since
    /// its previous sync and says which projections the change touched; one
    /// that does not (the default) lists every session and reports everything
    /// as changed. `force_full` asks for a whole read even when a delta would
    /// do, for a caller that just mutated the catalogue itself.
    fn sync_session_catalog(&self, force_full: bool) -> BackendFuture<'_, SessionCatalogSync> {
        let _ = force_full;
        Box::pin(async move { Ok(SessionCatalogSync::full(self.list_sessions(false).await?)) })
    }

    /// Confirms that the caller of the sync that returned `token` installed
    /// everything it flagged; see [`SessionCatalogSync::commit_token`].
    fn commit_session_catalog(&self, token: u64) {
        let _ = token;
    }

    /// Forgets the catalogue revision, so the next sync reads everything.
    fn reset_session_catalog(&self) {}

    /// The catalogue as of its last committed sync, for a caller that keeps
    /// it on disk. A revision whose apply was never committed is not in it,
    /// so a persisted position never claims more than the caller installed.
    fn committed_session_catalog(&self) -> Option<SessionCatalogSnapshot> {
        None
    }

    /// Installs a catalogue the caller kept from an earlier run, as committed,
    /// so the next sync asks only for what changed since. A backend without
    /// catalogue revisions ignores it.
    fn seed_session_catalog(&self, snapshot: SessionCatalogSnapshot) {
        let _ = snapshot;
    }

    /// Subscribes as the consumer of [`Self::sync_session_catalog`]: a backend
    /// with catalogue revisions may drop a `sidebar` event naming a revision
    /// its committed catalogue already holds, because this consumer's next
    /// sync would read nothing. Any other consumer uses [`Self::subscribe`],
    /// which never drops one.
    fn subscribe_session_catalog_consumer(
        &self,
    ) -> BackendResult<Box<dyn BackendEventSubscription>> {
        self.subscribe()
    }

    fn open_session(&self, session_id: VibexSessionId) -> BackendFuture<'_, AgentSession>;

    fn create_session(
        &self,
        request: MutationRequest<CreateAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession>;

    /// Creates a Logical Session whose Agent runs in its own terminal.
    ///
    /// Separate from [`Self::create_session`] because the two agree only on the
    /// row they produce: an ACP session materializes a runtime binding and
    /// owns a timeline, while a terminal session starts a CLI and owns none.
    /// A backend with no PTY answers with `terminal_session_unsupported`
    /// instead of pretending the mode exists.
    fn create_terminal_session(
        &self,
        request: MutationRequest<vibex_core::CreateTerminalSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "terminal_session_unsupported",
                "this backend cannot start terminal-mode sessions",
            ))
        })
    }

    /// Starts a terminal session's Agent again after its process ended.
    ///
    /// The session row survives a quit on purpose, so this is a restart of the
    /// same command rather than a new session. A backend with no PTY answers with
    /// `terminal_session_unsupported`.
    fn restart_terminal_session(
        &self,
        session_id: vibex_core::VibexSessionId,
    ) -> BackendFuture<'_, AgentSession> {
        let _ = session_id;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "terminal_session_unsupported",
                "this backend cannot restart terminal-mode sessions",
            ))
        })
    }

    fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage>;

    /// Reads one timeline item back at full payload depth.
    ///
    /// Pages and live events carry summary payloads, so a reader that opens a
    /// tool activity asks for the single item it is about to render. A backend
    /// that has no detail to offer answers with the summary item it already
    /// served, which keeps the call total rather than fallible.
    fn fetch_timeline_item(
        &self,
        request: FetchTimelineItemRequest,
    ) -> BackendFuture<'_, TimelineItem> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_timeline_item_unavailable",
                "Tool detail is unavailable on this backend",
            ))
        })
    }

    /// Reads one page of a session's user-turn index.
    ///
    /// The navigation read behind a conversation's turn list: every user turn,
    /// in order, with a bounded label and no window payload. A backend that
    /// cannot answer it leaves a client on the turns its loaded window holds,
    /// which is what it showed before the index existed.
    fn fetch_turn_index(
        &self,
        request: FetchTurnIndexRequest,
    ) -> BackendFuture<'_, TimelineTurnIndex> {
        let _ = request;
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_turn_index_unavailable",
                "the session's turn index is unavailable on this backend",
            ))
        })
    }

    /// Reads the desktop-owned timeline presentation preferences. Mobile uses
    /// this as the inherited base for its local overrides.
    fn get_timeline_display_settings(&self) -> BackendFuture<'_, AgentTimelineDisplaySettings> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_timeline_display_settings_unavailable",
                "Agent timeline display settings are unavailable on this backend",
            ))
        })
    }

    /// Updates the authority's timeline presentation preferences.
    fn set_timeline_display_settings(
        &self,
        _request: MutationRequest<AgentTimelineDisplaySettings>,
    ) -> BackendFuture<'_, AgentTimelineDisplaySettings> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_timeline_display_settings_unavailable",
                "Updating Agent timeline display settings is unavailable on this backend",
            ))
        })
    }

    /// Reads the unsent desktop composer draft currently held for `session_id`.
    fn get_composer_draft(&self, _session_id: VibexSessionId) -> BackendFuture<'_, Option<String>> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_composer_draft_unavailable",
                "Agent composer drafts are unavailable on this backend",
            ))
        })
    }

    /// Updates or clears the unsent composer draft held for `session_id`.
    fn set_composer_draft(
        &self,
        _session_id: VibexSessionId,
        _draft: Option<String>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_composer_draft_unavailable",
                "Updating Agent composer drafts is unavailable on this backend",
            ))
        })
    }

    /// Scans Agent CLI history files present on the authority host.
    fn scan_local_history(&self) -> BackendFuture<'_, vibex_core::LocalHistoryScanResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "local_history_unavailable",
                "Local history import is unavailable on this backend",
            ))
        })
    }

    /// Imports selected Agent CLI history sessions into the authority host.
    fn import_local_history(
        &self,
        _request: MutationRequest<Vec<vibex_core::LocalHistorySelection>>,
    ) -> BackendFuture<'_, vibex_core::LocalHistoryImportResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "local_history_unavailable",
                "Local history import is unavailable on this backend",
            ))
        })
    }

    fn fork_session(
        &self,
        _request: MutationRequest<ForkAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_session_fork_unavailable",
                "Agent session forking is unavailable on this backend",
            ))
        })
    }

    fn export_session_clone_bundle(
        &self,
        _request: SessionCloneExportRequest,
    ) -> BackendFuture<'_, SessionCloneBundle> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_session_clone_unavailable",
                "Agent session clone export is unavailable on this backend",
            ))
        })
    }

    fn import_session_clone_bundle(
        &self,
        _request: MutationRequest<SessionCloneImportRequest>,
    ) -> BackendFuture<'_, SessionCloneImportResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_session_clone_unavailable",
                "Agent session clone import is unavailable on this backend",
            ))
        })
    }

    fn usage_statistics(
        &self,
        _request: AgentUsageStatisticsRequest,
    ) -> BackendFuture<'_, AgentUsageStatistics> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_usage_statistics_unavailable",
                "Agent usage statistics are unavailable on this backend",
            ))
        })
    }

    fn agent_subscription_quota(
        &self,
        _agent_id: AgentId,
        _force_refresh: bool,
    ) -> BackendFuture<'_, AgentSubscriptionQuota> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_subscription_quota_unavailable",
                "Agent subscription quota telemetry is unavailable on this backend",
            ))
        })
    }

    fn list_agent_subscription_quotas(
        &self,
        _force_refresh: bool,
    ) -> BackendFuture<'_, AgentSubscriptionQuotaList> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_subscription_quota_unavailable",
                "Agent subscription quota telemetry is unavailable on this backend",
            ))
        })
    }

    /// Resolve a short-lived push/deep-link locator on the authoritative PC.
    /// Native backends that do not expose push routing keep the explicit
    /// unsupported default; remote backends override it with the typed RPC.
    fn resolve_opaque_locator(
        &self,
        _notification_id: String,
        _opaque_locator: String,
    ) -> BackendFuture<'_, RemoteDeepLinkResolution> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "remote_deep_link_unavailable",
                "opaque deep-link resolution is unavailable on this backend",
            ))
        })
    }

    fn send_message(
        &self,
        request: MutationRequest<SendAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>>;

    fn continue_turn(
        &self,
        request: MutationRequest<ContinueAgentTurnRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>>;

    fn interrupt(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, bool>;

    /// Whether the session's live runtime advertised native steering. Backends
    /// that cannot interrogate a live activation answer `false`, which keeps
    /// the native steering affordance hidden instead of failing.
    fn native_steering_supported(&self, _session_id: VibexSessionId) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    /// Injects a message into the turn that is already running. Backends
    /// without native steering return a capability error and callers fall back
    /// to interrupt + resend.
    fn steer_message(
        &self,
        _request: MutationRequest<SteerAgentMessageRequest>,
    ) -> BackendFuture<'_, SteerAgentMessageResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_steering_unavailable",
                "Native Agent steering is unavailable on this backend",
            ))
        })
    }

    fn resolve_permission(
        &self,
        request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'_, TimelineItem>;

    fn resolve_elicitation(
        &self,
        request: MutationRequest<ResolveElicitationRequest>,
    ) -> BackendFuture<'_, TimelineItem>;

    fn submit_ui_surface(
        &self,
        _request: MutationRequest<SubmitUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "ui_surface_unavailable",
                "Interactive UI surfaces are unavailable on this backend",
            ))
        })
    }

    fn dismiss_ui_surface(
        &self,
        _request: MutationRequest<DismissUiSurfaceRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "ui_surface_unavailable",
                "Interactive UI surfaces are unavailable on this backend",
            ))
        })
    }

    fn read_ui_surface_html(
        &self,
        _request: ReadUiSurfaceHtmlRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceHtmlResponse> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "ui_surface_unavailable",
                "HTML UI surfaces are unavailable on this backend",
            ))
        })
    }

    fn read_ui_surface_snapshot(
        &self,
        _request: ReadUiSurfaceSnapshotRequest,
    ) -> BackendFuture<'_, ReadUiSurfaceSnapshotResponse> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "ui_surface_unavailable",
                "HTML UI surface snapshots are unavailable on this backend",
            ))
        })
    }

    fn set_ui_surface_pinned(
        &self,
        _request: MutationRequest<SetUiSurfacePinnedRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "ui_surface_unavailable",
                "Pinning UI surfaces is unavailable on this backend",
            ))
        })
    }

    fn proxy_mcp_app_bridge(
        &self,
        _request: McpAppBridgeRequest,
    ) -> BackendFuture<'_, McpAppBridgeResponse> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "mcp_app_bridge_unavailable",
                "MCP App bridge is unavailable on this backend",
            ))
        })
    }

    /// Rewrites the latest user message of a session and re-runs its turn.
    fn replace_user_message(
        &self,
        request: MutationRequest<ReplaceUserMessagePayload>,
    ) -> BackendFuture<'_, Vec<TimelineItem>>;

    fn rename_session(
        &self,
        request: MutationRequest<RenameAgentSessionRequest>,
    ) -> BackendFuture<'_, AgentSession>;

    fn archive_session(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()>;

    /// Restores an archived session to the active list and returns its new
    /// snapshot, so a client can reinsert the row without a full refetch.
    fn unarchive_session(
        &self,
        request: MutationRequest<VibexSessionId>,
    ) -> BackendFuture<'_, AgentSession>;

    /// Lists archived top-level sessions, most recently archived first.
    ///
    /// The authority filters creation ownership before applying the caller's
    /// limit, capped at 500. Backends without this projection report it as
    /// unavailable.
    fn list_archived_sessions(&self, _limit: usize) -> BackendFuture<'_, Vec<AgentSession>> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_archived_sessions_unavailable",
                "Archived sessions are unavailable on this backend",
            ))
        })
    }

    /// Lists one page of archived top-level sessions with total count metadata.
    fn list_archived_sessions_page(
        &self,
        limit: usize,
        offset: usize,
    ) -> BackendFuture<'_, vibex_core::ArchivedSessionPage> {
        let fallback = self.list_archived_sessions(limit);
        Box::pin(async move {
            if offset > 0 {
                return Ok(vibex_core::ArchivedSessionPage::default());
            }
            let sessions = fallback.await?;
            let total_count = sessions.len();
            Ok(vibex_core::ArchivedSessionPage {
                sessions,
                total_count,
                has_more: false,
            })
        })
    }

    fn delete_session(&self, request: MutationRequest<VibexSessionId>) -> BackendFuture<'_, ()>;

    /// Server-side full-text timeline search across active sessions so remote
    /// clients can receive ranked snippets in a single compact RPC without
    /// downloading every session's raw history over the wire.
    fn search_sessions(
        &self,
        _query: String,
        _limit: u32,
    ) -> BackendFuture<'_, Vec<vibex_core::RemoteAgentSessionSearchHit>> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_session_search_unavailable",
                "Server-side session search is unavailable on this backend",
            ))
        })
    }

    fn list_runtime_options(&self) -> BackendFuture<'_, SessionRuntimeOptionCatalog>;

    /// Runs the one-time Agent-owned runtime option probe that populates the
    /// Agent's runtime option snapshot.
    fn probe_agent_runtime_options(
        &self,
        request: MutationRequest<AgentRuntimeOptionProbeRequest>,
    ) -> BackendFuture<'_, AgentRuntimeOptionProbeResult>;

    /// The per-Agent answers for the built-in tool panels.
    ///
    /// The panels reach an Agent the user never configured, so what a client
    /// renders is the authority's own record of who switched what off: a client
    /// that kept its own copy would show a default the runtime does not share.
    fn agent_tool_preferences(&self) -> BackendFuture<'_, vibex_core::AgentToolPreferences> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_tools_unavailable",
                "built-in tool panels are unavailable on this backend",
            ))
        })
    }

    /// Record one Agent's answer for one built-in tool panel.
    fn set_agent_tool_enabled(
        &self,
        _request: MutationRequest<vibex_core::AgentToolPreferenceUpdateRequest>,
    ) -> BackendFuture<'_, vibex_core::AgentToolPreferences> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_tools_unavailable",
                "built-in tool panels are unavailable on this backend",
            ))
        })
    }

    fn list_agent_auth_contexts(&self) -> BackendFuture<'_, Vec<AgentAuthContext>> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn list_agent_auth_methods(&self, _agent_id: AgentId) -> BackendFuture<'_, AgentAuthCatalog> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    /// Seeds the per-Agent authentication context when the authority has none.
    fn ensure_default_agent_auth_context(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthContext>;

    /// Re-probes the authentication methods an Agent advertises.
    fn refresh_agent_auth_methods(
        &self,
        request: MutationRequest<AgentId>,
    ) -> BackendFuture<'_, AgentAuthCatalog>;

    /// Discovers the model catalogue an Agent's own CLI advertises.
    ///
    /// Agents that own their catalogue are not served by a Provider endpoint,
    /// so the authority launches its bridge instead of the client.
    fn discover_agent_owned_model_catalog(
        &self,
        _request: AgentModelOwnedCatalogRequest,
    ) -> BackendFuture<'_, Vec<ProviderConfiguredModel>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Releases the credentials stored for one Agent and Provider profile.
    fn logout_agent(&self, _request: MutationRequest<AgentLogoutRequest>) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    /// Resolves one composer trigger against the authority's Agent catalogue,
    /// workspace file tree and Skills.
    fn discover_agent_commands(
        &self,
        _request: AgentCommandDiscoverRequest,
    ) -> BackendFuture<'_, AgentCommandDiscovery> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "composer_commands_unavailable",
                "composer command discovery is unavailable on this backend",
            ))
        })
    }

    /// Reads the live token-usage snapshot for one session.
    ///
    /// The counters live with the authority that runs the Agent, so a paired
    /// client reads them through the facade instead of an in-process handle.
    fn session_token_usage(
        &self,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<AgentTokenUsage>> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_session_token_usage_unavailable",
                "live session token usage is unavailable on this backend",
            ))
        })
    }

    /// Reads per-turn token usage summaries for one session.
    fn session_turn_token_usage(
        &self,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, Vec<AgentSessionTurnTokenUsage>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Executes one composer command against the authority's catalogue.
    fn execute_agent_command(
        &self,
        _request: MutationRequest<AgentCommandExecuteRequest>,
    ) -> BackendFuture<'_, AgentCommandExecuteResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_command_execute_unavailable",
                "Agent command execution is unavailable on this backend",
            ))
        })
    }

    /// Reads the durable state of one submitted message.
    ///
    /// The submission record lives with the authority that accepted it, so a
    /// paired client polls it through the same operation instead of giving up
    /// on delivery confirmation.
    fn agent_message_submission(
        &self,
        _request: GetMessageSubmissionRequest,
    ) -> BackendFuture<'_, MessageSubmissionState> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_message_submission_unavailable",
                "durable message submission is unavailable on this backend",
            ))
        })
    }

    /// Runs the legacy per-Agent interactive sign-in for a Provider profile.
    fn authenticate_agent(
        &self,
        _request: MutationRequest<AgentAuthenticateRequest>,
    ) -> BackendFuture<'_, AgentAuthenticateResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    /// Cancels a legacy per-Agent interactive sign-in.
    fn cancel_agent_authentication(
        &self,
        _request: MutationRequest<AgentAuthenticationCancelRequest>,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    /// Stores the credentials an Agent sign-in method collected for the
    /// Agent's Provider profile.
    fn update_agent_auth_environment(
        &self,
        _request: MutationRequest<AgentAuthEnvironmentUpdateRequest>,
    ) -> BackendFuture<'_, ProviderProfile> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn authenticate_agent_context(
        &self,
        _request: MutationRequest<AgentAuthContextAuthenticateRequest>,
    ) -> BackendFuture<'_, AgentAuthContextAuthenticateResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn get_agent_authentication_operation(
        &self,
        _operation_id: AgentAuthenticationOperationId,
    ) -> BackendFuture<'_, AgentAuthenticationOperation> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn forward_agent_auth_callback(
        &self,
        _request: MutationRequest<AgentAuthCallbackForwardRequest>,
    ) -> BackendFuture<'_, AgentAuthCallbackForwardResponse> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_auth_callback_forwarding_unavailable",
                "Remote Agent authentication callback forwarding is unavailable on this backend",
            ))
        })
    }

    fn cancel_agent_context_authentication(
        &self,
        _request: MutationRequest<AgentAuthContextCancelAuthenticationRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn verify_agent_auth_context(
        &self,
        _request: MutationRequest<AgentAuthContextVerifyRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn refresh_agent_auth_models(
        &self,
        _request: MutationRequest<AgentAuthContextRefreshModelsRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn preview_agent_auth_logout(
        &self,
        _auth_context_id: AgentAuthContextId,
    ) -> BackendFuture<'_, AgentAuthContextLogoutPreview> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn logout_agent_auth_context(
        &self,
        _request: MutationRequest<AgentAuthContextLogoutRequest>,
    ) -> BackendFuture<'_, AgentAuthContextMutationResult> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "agent_account_auth_unavailable",
                "Agent account authentication is unavailable on this backend",
            ))
        })
    }

    fn runtime_selection(
        &self,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState>;

    fn set_desired_runtime(
        &self,
        request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState>;

    fn cancel_runtime_switch(
        &self,
        request: MutationRequest<CancelAgentSessionRuntimeSwitchRequest>,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState>;
}
