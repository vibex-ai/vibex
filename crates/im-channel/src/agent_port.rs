use async_trait::async_trait;
use tokio::sync::broadcast;
use vibex_core::{
    AgentNotificationIntent, AgentSession, AgentSessionRuntimeSelectionState,
    CreateAgentSessionRequest, DismissUiSurfaceRequest, FetchTimelineRequest, ImRuntimeOptions,
    ResolveElicitationRequest, ResolvePermissionRequest, SendAgentMessageRequest,
    SetDesiredAgentSessionRuntimeRequest, SubmitUiSurfaceRequest, TimelineItem, TimelineLiveEvent,
    TimelinePage, VibexResult, VibexSessionId,
};

/// The narrow slice of the authoritative Agent runtime an IM channel needs.
///
/// Keeping this a port rather than depending on `vibex-agent` lets the channel
/// run against a mock in tests, and keeps the IM crate out of the ACP/provider
/// dependency graph.
#[async_trait]
pub trait ImAgentPort: Send + Sync + 'static {
    fn subscribe_timeline(&self) -> broadcast::Receiver<TimelineLiveEvent>;
    fn subscribe_session_updates(&self) -> broadcast::Receiver<AgentSession>;
    fn subscribe_notifications(&self) -> broadcast::Receiver<AgentNotificationIntent>;

    async fn get_session(&self, session_id: &VibexSessionId) -> VibexResult<AgentSession>;
    async fn list_sessions(&self, include_archived: bool) -> VibexResult<Vec<AgentSession>>;
    async fn fetch_timeline(&self, request: FetchTimelineRequest) -> VibexResult<TimelinePage>;
    async fn runtime_selection(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<AgentSessionRuntimeSelectionState>;
    async fn create_session(&self, request: CreateAgentSessionRequest)
    -> VibexResult<AgentSession>;
    async fn send_message(
        &self,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>>;
    /// Accepts a prompt without waiting for its turn to finish.
    ///
    /// The default keeps the blocking call, which is all a test needs. A host
    /// that serves a chat overrides this so one long turn does not hold the
    /// inbound queue and its reader can still press `/stop`.
    async fn submit_message(&self, request: SendAgentMessageRequest) -> VibexResult<()> {
        self.send_message(request).await.map(|_| ())
    }
    async fn interrupt(&self, session_id: &VibexSessionId) -> VibexResult<()>;
    async fn resolve_permission(
        &self,
        request: ResolvePermissionRequest,
    ) -> VibexResult<TimelineItem>;
    async fn resolve_elicitation(
        &self,
        request: ResolveElicitationRequest,
    ) -> VibexResult<TimelineItem>;
    async fn submit_ui_surface(
        &self,
        _request: SubmitUiSurfaceRequest,
    ) -> VibexResult<TimelineItem> {
        Err(vibex_core::VibexError::capability(
            "im_ui_surface_unavailable",
            "this channel host cannot submit UI surface cards",
        ))
    }
    async fn dismiss_ui_surface(
        &self,
        _request: DismissUiSurfaceRequest,
    ) -> VibexResult<TimelineItem> {
        Err(vibex_core::VibexError::capability(
            "im_ui_surface_unavailable",
            "this channel host cannot dismiss UI surface cards",
        ))
    }

    /// Reads the raw PNG snapshot bytes for an HTML UI surface, if available.
    async fn read_ui_surface_snapshot_bytes(
        &self,
        _session_id: &VibexSessionId,
        _surface_id: &vibex_core::UiSurfaceId,
    ) -> VibexResult<Option<Vec<u8>>> {
        Ok(None)
    }

    /// Applies a new desired runtime selection.
    ///
    /// The revisions in the request are the ones the options were read at, so a
    /// button pressed against a stale card loses to whoever changed the
    /// selection first instead of overwriting it.
    async fn set_desired_runtime(
        &self,
        _request: SetDesiredAgentSessionRuntimeRequest,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        Err(vibex_core::VibexError::capability(
            "im_runtime_selection_unavailable",
            "this channel host cannot change a session's runtime selection",
        ))
    }

    /// The Agent, model, effort and mode choices a bound session offers.
    async fn runtime_options(&self, _session_id: &VibexSessionId) -> VibexResult<ImRuntimeOptions> {
        Err(vibex_core::VibexError::capability(
            "im_runtime_options_unavailable",
            "this channel host cannot list a session's runtime options",
        ))
    }

    /// Pauses or resumes a Bot through the authoritative Bot runtime so live
    /// events, expressions, and queued wakes stay synchronized.
    async fn set_bot_paused(
        &self,
        _bot_id: &vibex_core::BotId,
        _paused: bool,
    ) -> VibexResult<Option<vibex_core::BotRecord>> {
        Ok(None)
    }

    /// Executes a human-approved Forge PR merge through the authoritative Forge ledger.
    async fn execute_forge_merge(
        &self,
        _idempotency_key: &str,
        _input: vibex_core::MergeChangeRequestInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "im_forge_unavailable",
            "this channel host cannot execute Repo Hub merge actions",
        ))
    }

    /// Executes a human-approved Forge issue or PR comment through the authoritative Forge ledger.
    async fn execute_forge_comment(
        &self,
        _idempotency_key: &str,
        _input: vibex_core::PostCommentInput,
    ) -> VibexResult<vibex_core::ForgeActionReceipt> {
        Err(vibex_core::VibexError::capability(
            "im_forge_unavailable",
            "this channel host cannot execute Repo Hub comment actions",
        ))
    }

    /// Executes a human-approved post-merge worktree cleanup decision (Clean or Keep).
    async fn execute_forge_cleanup_decision(
        &self,
        _input: vibex_core::MergeCleanupDecisionInput,
    ) -> VibexResult<vibex_core::MergeCleanupOffer> {
        Err(vibex_core::VibexError::capability(
            "im_forge_unavailable",
            "this channel host cannot execute Repo Hub cleanup actions",
        ))
    }

    /// Resolves a pending Cloud Assistant approval ticket (`Allow once` / `Deny`).
    async fn resolve_cloud_assistant_approval(
        &self,
        _request: vibex_core::CloudAssistantResolveApprovalRequest,
    ) -> VibexResult<vibex_core::CloudAssistantApprovalTicket> {
        Err(vibex_core::VibexError::capability(
            "im_cloud_assistant_unavailable",
            "this channel host cannot resolve Cloud Assistant approvals",
        ))
    }

    /// Resolves an outbound Cloud Assistant handoff consent request (`Send` / `Decline`).
    async fn resolve_cloud_assistant_handoff_consent(
        &self,
        _request: vibex_core::CloudAssistantResolveHandoffConsentRequest,
    ) -> VibexResult<vibex_core::CloudAssistantHandoffRecord> {
        Err(vibex_core::VibexError::capability(
            "im_cloud_assistant_unavailable",
            "this channel host cannot resolve Cloud Assistant handoff consent",
        ))
    }
}

/// The Agent port for administrative commands that never run a turn.
///
/// `vibex-server im list|pair|revoke|test` edits channel configuration, pairing
/// codes and bindings; none of it dispatches a prompt or resolves an approval.
/// Rather than start a runtime to satisfy the signature, those commands build
/// the service with this port and call only the administrative methods. Every
/// Agent operation fails loudly, so a future caller that reaches one gets a
/// capability error instead of silence.
pub struct AdministrativeAgent;

#[async_trait]
impl ImAgentPort for AdministrativeAgent {
    fn subscribe_timeline(&self) -> broadcast::Receiver<TimelineLiveEvent> {
        broadcast::channel(1).0.subscribe()
    }

    fn subscribe_session_updates(&self) -> broadcast::Receiver<AgentSession> {
        broadcast::channel(1).0.subscribe()
    }

    fn subscribe_notifications(&self) -> broadcast::Receiver<AgentNotificationIntent> {
        broadcast::channel(1).0.subscribe()
    }

    async fn get_session(&self, _session_id: &VibexSessionId) -> VibexResult<AgentSession> {
        Err(no_agent())
    }

    async fn list_sessions(&self, _include_archived: bool) -> VibexResult<Vec<AgentSession>> {
        Ok(Vec::new())
    }

    async fn fetch_timeline(&self, _request: FetchTimelineRequest) -> VibexResult<TimelinePage> {
        Err(no_agent())
    }

    async fn runtime_selection(
        &self,
        _session_id: &VibexSessionId,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        Err(no_agent())
    }

    async fn create_session(
        &self,
        _request: CreateAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        Err(no_agent())
    }

    async fn send_message(
        &self,
        _request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        Err(no_agent())
    }

    async fn interrupt(&self, _session_id: &VibexSessionId) -> VibexResult<()> {
        Err(no_agent())
    }

    async fn resolve_permission(
        &self,
        _request: ResolvePermissionRequest,
    ) -> VibexResult<TimelineItem> {
        Err(no_agent())
    }

    async fn resolve_elicitation(
        &self,
        _request: ResolveElicitationRequest,
    ) -> VibexResult<TimelineItem> {
        Err(no_agent())
    }
}

fn no_agent() -> vibex_core::VibexError {
    vibex_core::VibexError::capability(
        "im_administrative_only",
        "this channel service was built for administration and hosts no Agent",
    )
}
