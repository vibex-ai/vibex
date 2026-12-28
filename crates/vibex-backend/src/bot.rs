//! Platform-neutral Bot backend trait consumed by desktop, mobile, and TUI
//! clients.

use vibex_core::{
    AgentSession, BotBtwRequest, BotBtwResponse, BotDirectContextResetState, BotDreamReport,
    BotEvent, BotExportBundleResult, BotHomeSessionSummary, BotId, BotInboxMark, BotInboxMarkState,
    BotItem, BotItemId, BotItemStatus, BotLiveCaptureScope, BotLiveCoPilotEvent,
    BotLiveCoPilotMode, BotLiveCoPilotSnapshot, BotLiveConfirmResolution, BotLiveConfirmSource,
    BotLivePlatformCapabilities, BotLiveSummary, BotManagedSessionRecord, BotManagedSessionSummary,
    BotMemoryJournalEntry, BotMemorySnapshot, BotNeedsYouEntry, BotPeerCollaborationOutcome,
    BotPeerCollaborationRequest, BotRecord, BotRoomMessage, BotRoomRecord, BotRoomRouteOutcome,
    BotSessionLink, BotSoulDriftResolution, BotStatusSnapshot, BotSuggestionStatus,
    BotTidyUpOutcome, BotTidyUpProposal, BotTodayDigest, BotUpNextSuggestion, BotWait, BotWaitId,
    ComputerRect, CreateBotRequest, CreateBotRoomRequest, CreateBotRoutineRequest,
    DeicticPointerContext, ForgetBotMemoryRequest, HandOverSessionRequest, HandOverSessionResult,
    HandOverWorkspaceRequest, HandOverWorkspaceResult, ProjectId, SaveBotMemoryRequest,
    ScheduledTask, ScheduledTaskId, SendBotMessageRequest, StartBotLiveCoPilotRequest,
    SteerAgentMessageRequest, SteerAgentMessageResult, TimelineItem, UpdateBotRequest,
    UpdateBotRoomRequest, VibexSessionId,
};

use crate::{BackendBound, BackendError, BackendFuture, BackendResult, MutationRequest};

/// Live Bot event stream subscription (expression changes, Needs You updates,
/// First Look check updates, and Bot CRUD).
pub trait BotEventSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<BotEvent>>;
}

/// Bounded Bot Live Co-Pilot event stream subscription (phase transitions,
/// transcript deltas, pointer anchors, overlays, confirmations, and archival).
pub trait BotLiveEventSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<BotLiveCoPilotEvent>>;
}

pub trait BotBackend: BackendBound {
    fn subscribe_bot_events(&self) -> BackendResult<Box<dyn BotEventSubscription>>;

    fn list_bots(&self, include_archived: bool) -> BackendFuture<'_, Vec<BotRecord>>;

    fn get_bot(&self, bot_id: BotId) -> BackendFuture<'_, BotRecord>;

    fn create_bot(&self, request: CreateBotRequest) -> BackendFuture<'_, BotRecord>;

    fn update_bot(&self, bot_id: BotId, request: UpdateBotRequest) -> BackendFuture<'_, BotRecord>;

    fn delete_bot(&self, bot_id: BotId) -> BackendFuture<'_, bool>;

    fn pause_bot(&self, bot_id: BotId) -> BackendFuture<'_, BotRecord>;

    fn resume_bot(&self, bot_id: BotId) -> BackendFuture<'_, BotRecord>;

    fn pause_all_bots(&self) -> BackendFuture<'_, usize>;

    fn resume_all_bots(&self) -> BackendFuture<'_, usize>;

    fn start_fresh_home_chat(&self, bot_id: BotId) -> BackendFuture<'_, AgentSession>;

    fn switch_home_session(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, AgentSession>;

    fn create_direct_topic(
        &self,
        bot_id: BotId,
        title: Option<String>,
    ) -> BackendFuture<'_, AgentSession>;

    /// Fire-and-forget pre-warming of a hidden standby direct topic for `bot_id`.
    /// Backends that do not support standby pre-warming treat this as a no-op.
    fn prepare_standby_topic(&self, _bot_id: BotId) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    fn rename_direct_topic(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
        title: String,
    ) -> BackendFuture<'_, AgentSession>;

    fn archive_direct_topic(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
        archived: bool,
    ) -> BackendFuture<'_, AgentSession>;

    fn delete_direct_topic(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, bool>;

    fn fork_btw_to_topic(
        &self,
        bot_id: BotId,
        source_session_id: VibexSessionId,
        question: String,
        answer: String,
    ) -> BackendFuture<'_, AgentSession>;

    fn request_direct_context_reset(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, BotDirectContextResetState>;

    fn cancel_direct_context_reset(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, BotDirectContextResetState>;

    fn list_home_sessions(&self, bot_id: BotId) -> BackendFuture<'_, Vec<BotHomeSessionSummary>>;

    fn list_bot_sessions(&self, bot_id: BotId) -> BackendFuture<'_, Vec<BotSessionLink>>;

    fn send_bot_message(
        &self,
        request: SendBotMessageRequest,
    ) -> BackendFuture<'_, Vec<TimelineItem>>;

    /// Bot-aware native steering into an active owner Bot turn. Backends
    /// without native Bot steering return a capability error so callers fall
    /// back to serialized interrupt + `send_bot_message`.
    fn steer_bot_message(
        &self,
        _request: MutationRequest<SteerAgentMessageRequest>,
    ) -> BackendFuture<'_, SteerAgentMessageResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_steering_unavailable",
                "Native Bot steering is unavailable on this backend",
            ))
        })
    }

    fn get_bot_status(&self, bot_id: BotId) -> BackendFuture<'_, BotStatusSnapshot>;

    fn list_bot_statuses(&self) -> BackendFuture<'_, Vec<BotStatusSnapshot>>;

    fn list_needs_you(&self, bot_id: Option<BotId>) -> BackendFuture<'_, Vec<BotNeedsYouEntry>>;

    fn mark_inbox_state(
        &self,
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
    ) -> BackendFuture<'_, BotInboxMark>;

    fn memory_snapshot(&self, bot_id: BotId) -> BackendFuture<'_, BotMemorySnapshot>;

    fn save_memory(
        &self,
        request: SaveBotMemoryRequest,
    ) -> BackendFuture<'_, BotMemoryJournalEntry>;

    fn forget_memory(
        &self,
        request: ForgetBotMemoryRequest,
    ) -> BackendFuture<'_, Option<BotMemoryJournalEntry>>;

    fn undo_memory(
        &self,
        bot_id: BotId,
        entry_id: String,
    ) -> BackendFuture<'_, BotMemoryJournalEntry>;

    fn resolve_soul_drift(
        &self,
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
    ) -> BackendFuture<'_, BotRecord>;

    fn list_items(&self, bot_id: BotId, include_closed: bool) -> BackendFuture<'_, Vec<BotItem>>;

    fn update_item_status(
        &self,
        item_id: BotItemId,
        status: BotItemStatus,
        summary: Option<String>,
    ) -> BackendFuture<'_, BotItem>;

    fn snooze_item(&self, item_id: BotItemId, until_ms: i64) -> BackendFuture<'_, BotItem>;

    fn dismiss_item(&self, item_id: BotItemId) -> BackendFuture<'_, BotItem>;

    fn accept_offer(
        &self,
        bot_id: BotId,
        offer_key: String,
        grant_project_id: Option<ProjectId>,
    ) -> BackendFuture<'_, BotRecord>;

    fn dismiss_offer(&self, bot_id: BotId, offer_key: String) -> BackendFuture<'_, BotRecord>;

    fn list_waits(&self, bot_id: BotId) -> BackendFuture<'_, Vec<BotWait>>;

    fn cancel_wait(&self, wait_id: BotWaitId) -> BackendFuture<'_, bool>;

    fn hand_over_workspace(
        &self,
        request: HandOverWorkspaceRequest,
    ) -> BackendFuture<'_, HandOverWorkspaceResult>;

    fn hand_over_session(
        &self,
        request: HandOverSessionRequest,
    ) -> BackendFuture<'_, HandOverSessionResult>;

    fn release_managed_session(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<BotManagedSessionRecord>>;

    fn resume_managed_session(
        &self,
        bot_id: BotId,
        session_id: VibexSessionId,
    ) -> BackendFuture<'_, BotManagedSessionRecord>;

    fn list_managed_sessions(
        &self,
        bot_id: Option<BotId>,
        include_released: bool,
    ) -> BackendFuture<'_, Vec<BotManagedSessionSummary>>;

    fn get_today_digest(
        &self,
        bot_id: Option<BotId>,
        window_hours: Option<u32>,
    ) -> BackendFuture<'_, BotTodayDigest>;

    fn run_tidy_up(
        &self,
        bot_id: BotId,
        proposal: BotTidyUpProposal,
    ) -> BackendFuture<'_, BotTidyUpOutcome>;

    fn list_suggestions(&self, bot_id: BotId) -> BackendFuture<'_, Vec<BotUpNextSuggestion>>;

    fn update_suggestion(
        &self,
        bot_id: BotId,
        suggestion_id: String,
        status: BotSuggestionStatus,
    ) -> BackendFuture<'_, BotUpNextSuggestion>;

    fn ask_btw(&self, request: BotBtwRequest) -> BackendFuture<'_, BotBtwResponse>;

    fn export_bundle(
        &self,
        bot_id: BotId,
        include_memory: bool,
    ) -> BackendFuture<'_, BotExportBundleResult>;

    fn import_bundle(
        &self,
        archive_base64: String,
        name_override: Option<String>,
    ) -> BackendFuture<'_, BotRecord>;

    fn collaborate_between_bots(
        &self,
        request: BotPeerCollaborationRequest,
    ) -> BackendFuture<'_, BotPeerCollaborationOutcome>;

    fn create_bot_room(&self, request: CreateBotRoomRequest) -> BackendFuture<'_, BotRoomRecord>;

    fn update_bot_room(&self, request: UpdateBotRoomRequest) -> BackendFuture<'_, BotRoomRecord>;

    fn delete_bot_room(&self, room_id: String) -> BackendFuture<'_, ()>;

    fn list_bot_rooms(&self) -> BackendFuture<'_, Vec<BotRoomRecord>>;

    fn list_bot_room_messages(
        &self,
        room_id: String,
        limit: Option<usize>,
    ) -> BackendFuture<'_, Vec<BotRoomMessage>>;

    fn route_bot_room_message(
        &self,
        room_id: String,
        sender_label: String,
        text: String,
        peer_requested_bot_ids: Vec<BotId>,
    ) -> BackendFuture<'_, BotRoomRouteOutcome>;

    fn list_bot_routines(&self, bot_id: BotId) -> BackendFuture<'_, Vec<ScheduledTask>>;

    fn create_bot_routine(
        &self,
        request: CreateBotRoutineRequest,
    ) -> BackendFuture<'_, ScheduledTask>;

    fn set_bot_routine_paused(
        &self,
        task_id: ScheduledTaskId,
        paused: bool,
    ) -> BackendFuture<'_, ScheduledTask>;

    fn delete_bot_routine(&self, task_id: ScheduledTaskId) -> BackendFuture<'_, ScheduledTask>;

    fn run_dream_distillation(
        &self,
        bot_id: BotId,
        apply_immediately: bool,
    ) -> BackendFuture<'_, BotDreamReport>;

    fn list_peer_instances(&self) -> BackendFuture<'_, Vec<vibex_core::PeerInstanceSummary>>;

    fn upsert_peer_instance(
        &self,
        request: vibex_core::UpsertPeerInstanceRequest,
    ) -> BackendFuture<'_, vibex_core::PeerInstanceRecord>;

    fn remove_peer_instance(&self, instance_id: String) -> BackendFuture<'_, bool>;

    fn list_remote_grants(
        &self,
        bot_id: BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteGrant>>;

    fn set_remote_grant(
        &self,
        request: vibex_core::SetBotRemoteGrantRequest,
    ) -> BackendFuture<'_, vibex_core::BotRemoteGrant>;

    fn remove_remote_grant(&self, grant_id: String) -> BackendFuture<'_, bool>;

    fn set_bot_peer_link_preset(
        &self,
        _bot_id: BotId,
        _preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, BotRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Bot peer link preset is not supported by this backend",
            ))
        })
    }

    fn list_bot_peer_link_overrides(
        &self,
        _bot_id: BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerLinkOverride>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn upsert_bot_peer_link_override(
        &self,
        _request: vibex_core::UpsertBotPeerLinkOverrideRequest,
    ) -> BackendFuture<'_, vibex_core::BotPeerLinkOverride> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Bot peer link overrides are not supported by this backend",
            ))
        })
    }

    fn remove_bot_peer_link_override(
        &self,
        _bot_id: BotId,
        _instance_id: String,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    fn list_peer_inbound_collaborations(
        &self,
        _bot_id: BotId,
        _include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotPeerInboundCollaborationRecord>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn resolve_peer_inbound_collaboration(
        &self,
        _collaboration_id: String,
        _action: vibex_core::ResolvePeerInboundAction,
    ) -> BackendFuture<'_, vibex_core::BotPeerInboundCollaborationRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Resolving inbound peer collaborations is not supported by this backend",
            ))
        })
    }

    fn cancel_peer_collaboration(
        &self,
        _delegation_id: String,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Canceling peer collaborations is not supported by this backend",
            ))
        })
    }

    fn approve_outbound_peer_consensus(
        &self,
        _delegation_id: String,
        _approved: bool,
    ) -> BackendFuture<'_, vibex_core::BotRemoteDelegationRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Approving outbound peer consensus is not supported by this backend",
            ))
        })
    }

    fn promote_peer_collaboration_to_room(
        &self,
        _delegation_id: String,
        _title: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRoomRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Promoting peer collaborations to a room is not supported by this backend",
            ))
        })
    }

    fn list_bot_room_shared_items(
        &self,
        _room_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRoomSharedItemRecord>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn upsert_bot_room_shared_item(
        &self,
        _request: vibex_core::UpsertBotRoomSharedItemRequest,
    ) -> BackendFuture<'_, vibex_core::BotRoomSharedItemRecord> {
        Box::pin(async {
            Err(crate::BackendError::unsupported(
                "bot_peer_link_unsupported",
                "Managing room shared checklist items is not supported by this backend",
            ))
        })
    }

    fn delete_bot_room_shared_item(
        &self,
        _room_id: String,
        _item_id: String,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    fn list_remote_delegations(
        &self,
        bot_id: Option<BotId>,
        include_terminal: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::BotRemoteDelegationRecord>>;

    fn resolve_remote_approval(
        &self,
        local_approval_id: String,
        response: vibex_core::PermissionResponseKind,
        note: Option<String>,
    ) -> BackendFuture<'_, vibex_core::BotRemoteApprovalRecord>;

    fn read_remote_delegation_timeline(
        &self,
        delegation_id: String,
        after_sequence: Option<i64>,
        limit: Option<u32>,
    ) -> BackendFuture<'_, vibex_core::TimelinePage>;

    fn list_remote_discoverable_peer_bots(
        &self,
        instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::DiscoverablePeerBotSummary>>;

    fn list_peer_workspaces(
        &self,
        instance_id: String,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerWorkspaceSummary>>;

    fn list_peer_direct_messages(
        &self,
        _instance_id: String,
        _remote_bot_id: BotId,
    ) -> BackendFuture<'_, Vec<vibex_core::PeerDirectChatMessage>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn send_peer_direct_message(
        &self,
        _request: vibex_core::SendPeerDirectChatRequest,
    ) -> BackendFuture<'_, vibex_core::PeerDirectChatMessage> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "peer_direct_chat_unavailable",
                "direct peer Bot chat is unavailable on this backend",
            ))
        })
    }

    fn clear_peer_direct_messages(
        &self,
        _instance_id: String,
        _remote_bot_id: BotId,
    ) -> BackendFuture<'_, usize> {
        Box::pin(async { Ok(0) })
    }

    fn list_inbound_peer_links(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::InboundPeerLinkSummary>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn push_reciprocal_peer_link(
        &self,
        _instance_id: String,
        _pairing_link: String,
        _sender_display_name: Option<String>,
        _default_preset: vibex_core::BotPeerLinkPreset,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async { Ok(false) })
    }

    // -------------------------------------------------------------------------
    // Bot Live Co-Pilot (full-duplex voice, vision & collaborative control)
    // -------------------------------------------------------------------------

    fn subscribe_bot_live_events(&self) -> BackendResult<Box<dyn BotLiveEventSubscription>> {
        Err(BackendError::unsupported(
            "bot_live_unavailable",
            "Bot SayGo is unavailable on this backend",
        ))
    }

    fn probe_bot_live_capabilities(&self) -> BackendFuture<'_, BotLivePlatformCapabilities> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn get_bot_live_snapshot(&self) -> BackendFuture<'_, Option<BotLiveCoPilotSnapshot>> {
        Box::pin(async { Ok(None) })
    }

    fn start_bot_live_copilot(
        &self,
        _request: StartBotLiveCoPilotRequest,
    ) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn stop_bot_live_copilot(
        &self,
        _reason: Option<String>,
    ) -> BackendFuture<'_, Option<BotLiveSummary>> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn send_bot_live_text(&self, _text: String) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn set_bot_live_mode(
        &self,
        _mode: BotLiveCoPilotMode,
    ) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn set_bot_live_muted(&self, _muted: bool) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn pause_bot_live_copilot(&self) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn resume_bot_live_copilot(&self) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn hard_stop_bot_live_copilot(
        &self,
        _reason: Option<String>,
    ) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn resolve_bot_live_confirm(
        &self,
        _request_id: String,
        _approved: bool,
        _source: BotLiveConfirmSource,
    ) -> BackendFuture<'_, BotLiveConfirmResolution> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn set_bot_live_confirm_hover(&self, _hovered: bool) -> BackendFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn ingest_bot_live_pointer_click(&self, _x: f64, _y: f64) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn ingest_bot_live_circle_region(
        &self,
        _rect: ComputerRect,
    ) -> BackendFuture<'_, DeicticPointerContext> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn set_bot_live_capture_scope(
        &self,
        _scope: BotLiveCaptureScope,
    ) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn replay_bot_live_demo(&self) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn save_bot_live_demo(
        &self,
        _topic: Option<String>,
    ) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    fn clear_bot_live_demo(&self) -> BackendFuture<'_, BotLiveCoPilotSnapshot> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_live_unavailable",
                "Bot SayGo is unavailable on this backend",
            ))
        })
    }

    // -------------------------------------------------------------------------
    // Bot workspace files, memory docs, and immediate routine execution
    // -------------------------------------------------------------------------

    fn list_bot_workspace_files(
        &self,
        _bot_id: BotId,
        _relative_dir: Option<String>,
    ) -> BackendFuture<'_, Vec<vibex_core::BotWorkspaceFileEntry>> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_workspace_files_unavailable",
                "Bot workspace files are unavailable on this backend",
            ))
        })
    }

    fn read_bot_workspace_file(
        &self,
        _bot_id: BotId,
        _relative_path: String,
        _max_bytes: Option<usize>,
    ) -> BackendFuture<'_, String> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_workspace_files_unavailable",
                "Bot workspace files are unavailable on this backend",
            ))
        })
    }

    fn read_bot_doc(
        &self,
        _bot_id: BotId,
        _doc: vibex_core::BotDocKind,
    ) -> BackendFuture<'_, vibex_core::BotDocReadResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_doc_unavailable",
                "Bot memory documents are unavailable on this backend",
            ))
        })
    }

    fn write_bot_doc(
        &self,
        _bot_id: BotId,
        _doc: vibex_core::BotDocKind,
        _content: String,
    ) -> BackendFuture<'_, vibex_core::BotDocWriteResponse> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_doc_unavailable",
                "Bot memory documents are unavailable on this backend",
            ))
        })
    }

    fn run_bot_routine_now(
        &self,
        _bot_id: BotId,
        _task_id: ScheduledTaskId,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "bot_routine_run_now_unavailable",
                "Running Bot routines immediately is unavailable on this backend",
            ))
        })
    }

    // -------------------------------------------------------------------------
    // Cloud Assistants
    // -------------------------------------------------------------------------

    fn list_cloud_assistant_connectors(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConnectorSummary>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn list_cloud_assistant_accounts(
        &self,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantAccountView>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn connect_cloud_assistant(
        &self,
        _request: vibex_core::CloudAssistantConnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantConnectResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn reconnect_cloud_assistant(
        &self,
        _request: vibex_core::CloudAssistantReconnectRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn disconnect_cloud_assistant(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, bool> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn update_cloud_assistant_account(
        &self,
        _request: vibex_core::CloudAssistantAccountUpdateRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn list_cloud_assistant_conversations(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantConversationView>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn open_cloud_assistant_conversation(
        &self,
        _request: vibex_core::CloudAssistantOpenConversationRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantOpenConversationResult> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn retry_cloud_assistant_sync(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantAccountView> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn cancel_cloud_assistant_turn(
        &self,
        _account_id: vibex_core::CloudAssistantAccountId,
        _session_id: Option<VibexSessionId>,
    ) -> BackendFuture<'_, ()> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn list_cloud_assistant_handoffs(
        &self,
        _bot_id: Option<BotId>,
        _active_only: bool,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffRecord>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn resolve_cloud_assistant_approval(
        &self,
        _request: vibex_core::CloudAssistantResolveApprovalRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantApprovalTicket> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn resolve_cloud_assistant_handoff_consent(
        &self,
        _request: vibex_core::CloudAssistantResolveHandoffConsentRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn cancel_cloud_assistant_handoff(
        &self,
        _handoff_id: String,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffRecord> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }

    fn list_cloud_assistant_handoff_grants(
        &self,
        _target_account_id: Option<vibex_core::CloudAssistantAccountId>,
    ) -> BackendFuture<'_, Vec<vibex_core::CloudAssistantHandoffGrant>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn update_cloud_assistant_handoff_grant(
        &self,
        _request: vibex_core::CloudAssistantHandoffGrantRequest,
    ) -> BackendFuture<'_, vibex_core::CloudAssistantHandoffGrant> {
        Box::pin(async {
            Err(BackendError::unsupported(
                "cloud_assistant_unavailable",
                "Cloud Assistants are unavailable on this backend",
            ))
        })
    }
}
