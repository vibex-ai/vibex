use super::*;

#[test]
fn hidden_agent_projections_update_without_repainting_other_routes() {
    assert!(agent_projection_should_repaint("agent", true));
    assert!(!agent_projection_should_repaint("usage", true));
    assert!(!agent_projection_should_repaint("management", true));
    assert!(!agent_projection_should_repaint("agent", false));

    assert!(timeline_batch_should_repaint("usage", true, false, false));
    assert!(timeline_batch_should_repaint("agent", false, true, false));
    assert!(timeline_batch_should_repaint("agent", false, false, true));
    assert!(!timeline_batch_should_repaint("usage", false, true, false));
    assert!(!timeline_batch_should_repaint(
        "management",
        false,
        false,
        true
    ));

    // A batch that only touched the focused timeline stays off the shell.
    assert_eq!(
        timeline_batch_repaint("agent", false, false, false, true, false),
        RuntimeUiRepaint::timeline()
    );
    assert_eq!(
        timeline_batch_repaint("agent", false, false, false, false, true),
        RuntimeUiRepaint::timeline()
    );
    // Unread badges still need the shell; child rail updates repaint only
    // the child Agent rail boundary.
    assert_eq!(
        timeline_batch_repaint("agent", true, false, false, false, false),
        RuntimeUiRepaint::shell()
    );
    assert_eq!(
        timeline_batch_repaint("agent", false, false, true, false, false),
        RuntimeUiRepaint::child_rail()
    );
    // A sidebar timestamp alone repaints the sidebar.
    assert_eq!(
        timeline_batch_repaint("agent", false, true, false, false, false),
        RuntimeUiRepaint::sidebar()
    );
    assert_eq!(
        timeline_batch_repaint("usage", false, true, false, false, false),
        RuntimeUiRepaint::sidebar()
    );
    // A message that lands in the focused session touches both.
    let both = timeline_batch_repaint("agent", false, true, false, true, false);
    assert!(both.dirty && both.timeline && both.sidebar && !both.shell);
    // A route that does not draw the timeline draws nothing at all.
    assert_eq!(
        timeline_batch_repaint("usage", false, false, false, true, false),
        RuntimeUiRepaint::none()
    );
}

#[test]
fn a_shell_repaint_wins_over_a_timeline_one_in_one_batch() {
    let mut batch = RuntimeUiRepaint::none();
    batch.merge(RuntimeUiRepaint::timeline());
    assert!(batch.dirty && batch.timeline && !batch.shell);
    let mut both = RuntimeUiRepaint::sidebar();
    both.merge(RuntimeUiRepaint::timeline());
    assert!(both.dirty && both.sidebar && both.timeline && !both.shell);
    batch.merge(RuntimeUiRepaint::shell());
    assert!(batch.dirty && batch.shell);
    // A clean source leaves the batch as it was.
    batch.merge(RuntimeUiRepaint::none());
    assert!(batch.dirty && batch.shell);

    // Surface-only timeline deltas stay narrow until a broader timeline
    // repaint merges in, and unread badges / refetch still escalate.
    let mut narrow = RuntimeUiRepaint::timeline_surface_only();
    assert!(narrow.dirty && narrow.timeline_surface_only && !narrow.timeline && !narrow.shell);
    narrow.merge(RuntimeUiRepaint::timeline_surface_only());
    assert!(narrow.timeline_surface_only && !narrow.timeline);
    narrow.merge(RuntimeUiRepaint::timeline());
    assert!(narrow.timeline && !narrow.timeline_surface_only);

    assert_eq!(
        timeline_batch_repaint_narrowed("agent", false, false, false, true, false, true),
        RuntimeUiRepaint::timeline_surface_only()
    );
    assert_eq!(
        timeline_batch_repaint_narrowed("agent", false, false, false, true, true, true),
        RuntimeUiRepaint::timeline()
    );
    assert_eq!(
        timeline_batch_repaint_narrowed("agent", true, false, false, true, false, true),
        RuntimeUiRepaint::shell()
    );
}

#[test]
fn streaming_only_batches_wait_for_the_animation_budget() {
    let session_id = VibexSessionId::new();
    let delta_item = timeline_item_with_payload(
        &session_id,
        1,
        TimelineSource::Agent,
        TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
            text_delta: "token".into(),
            chunk_index: 0,
            phase: Some(AgentMessagePhase::FinalAnswer),
        }),
    );
    let streaming = RuntimeUiSignal::Event(Box::new(DesktopEvent::Timeline(TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: delta_item.sequence,
        item: delta_item,
    })));
    assert_eq!(
        runtime_ui_coalesce_delay(Some(&streaming)),
        RUNTIME_UI_STREAMING_COALESCE_DELAY
    );
    assert_eq!(
        runtime_ui_coalesce_delay(Some(&RuntimeUiSignal::SidebarInvalidated)),
        RUNTIME_UI_SIGNAL_COALESCE_DELAY
    );
    assert_eq!(
        runtime_ui_coalesce_delay(None),
        RUNTIME_UI_SIGNAL_COALESCE_DELAY
    );
}

#[test]
fn hidden_timeline_streaming_work_waits_for_the_agent_surface() {
    assert!(!should_defer_timeline_streaming_work("agent", false));
    assert!(should_defer_timeline_streaming_work("agent", true));
    assert!(should_defer_timeline_streaming_work("usage", false));
    assert!(should_defer_timeline_streaming_work("management", false));

    let session_id = VibexSessionId::new();
    let valid_item = indexed_timeline_item(&session_id, 1, "valid");
    let valid_event = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: valid_item.sequence,
        item: valid_item.clone(),
    };
    assert!(timeline_live_event_is_well_formed(&valid_event));
    assert!(timeline_live_event_updates_sidebar_timestamp(&valid_event));
    let streaming_item = timeline_item_with_payload(
        &session_id,
        2,
        TimelineSource::Agent,
        TimelinePayload::Reasoning(ReasoningPayload {
            text: "thinking".into(),
            is_final: false,
        }),
    );
    let streaming_event = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: streaming_item.sequence,
        item: streaming_item,
    };
    assert!(!timeline_live_event_updates_sidebar_timestamp(
        &streaming_event
    ));
    assert!(timeline_live_event_is_streaming_only(&streaming_event));
    assert!(!timeline_batch_requires_auto_continue_refresh(
        std::slice::from_ref(&streaming_event)
    ));
    let final_reasoning_item = timeline_item_with_payload(
        &session_id,
        3,
        TimelineSource::Agent,
        TimelinePayload::Reasoning(ReasoningPayload {
            text: "done".into(),
            is_final: true,
        }),
    );
    assert!(timeline_live_event_updates_sidebar_timestamp(
        &TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: final_reasoning_item.sequence,
            item: final_reasoning_item,
        }
    ));
    assert!(timeline_batch_requires_auto_continue_refresh(&[
        TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 3,
            item: timeline_item_with_payload(
                &session_id,
                3,
                TimelineSource::Agent,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "done".into(),
                    is_final: true,
                }),
            ),
        },
    ]));
    let delta_item = timeline_item_with_payload(
        &session_id,
        4,
        TimelineSource::Agent,
        TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
            text_delta: "answer".into(),
            chunk_index: 0,
            phase: Some(AgentMessagePhase::FinalAnswer),
        }),
    );
    assert!(!timeline_live_event_updates_sidebar_timestamp(
        &TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: delta_item.sequence,
            item: delta_item,
        }
    ));
    assert!(timeline_live_event_is_streaming_only(&TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 4,
        item: timeline_item_with_payload(
            &session_id,
            4,
            TimelineSource::Agent,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "answer".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::FinalAnswer),
            }),
        ),
    }));
    assert!(timeline_batch_requires_auto_continue_refresh(&[
        TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 4,
            item: timeline_item_with_payload(
                &session_id,
                4,
                TimelineSource::Agent,
                TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                    text_delta: "answer".into(),
                    chunk_index: 0,
                    phase: Some(AgentMessagePhase::FinalAnswer),
                }),
            ),
        },
    ]));
    let mut mismatched_item = valid_item;
    mismatched_item.session_id = VibexSessionId::new();
    assert!(!timeline_live_event_updates_sidebar_timestamp(
        &TimelineLiveEvent {
            session_id,
            sequence: mismatched_item.sequence,
            item: mismatched_item,
        }
    ));

    assert!(session_update_should_repaint("agent", false, true, false));
    assert!(!session_update_should_repaint("usage", false, true, false));
    assert!(session_update_should_repaint("usage", false, false, true));
    assert!(!session_update_should_repaint(
        "management",
        true,
        true,
        false
    ));

    let session = AgentSession {
        id: VibexSessionId::new(),
        title: "Streaming session".into(),
        project_id: ProjectId::new(),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/tmp/vibex-streaming-session".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Running,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 2,
        last_message_at_ms: 2,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };
    let mut timestamp_only_update = session.clone();
    timestamp_only_update.updated_at_ms = 3;
    timestamp_only_update.last_message_at_ms = 4;
    assert!(!session_snapshot_sidebar_changed(
        Some(&session),
        &timestamp_only_update
    ));
    let mut state_update = timestamp_only_update;
    state_update.state = AgentSessionState::Idle;
    assert!(session_snapshot_sidebar_changed(
        Some(&session),
        &state_update
    ));

    let source = crate::app::app_source();
    let event_bridge = source
        .split_once("    fn attach_event_stream(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_overview("))
        .map(|(body, _)| body)
        .expect("desktop event bridge should remain inspectable");
    assert!(event_bridge.contains("agent_streaming_surface_visible.load"));
    assert!(event_bridge.contains("timeline_live_event_is_streaming_only(event)"));
}

/// A terminal Agent's activity is sidebar shape, not a hidden detail.
///
/// The sidebar draws from a cached projection, so a snapshot only reaches
/// the rows when the comparison says the shape moved. The observation is
/// that shape: it is what the row's mark and the workspace aggregate report.
/// Comparing the lifecycle state alone meant a terminal session's cache was
/// never invalidated by its own observation, so the drawer kept painting the
/// reading the row was first built with and a native terminal never stopped
/// looking idle however the CLI inside it moved.
#[test]
fn a_terminal_sessions_activity_is_sidebar_shape() {
    let mut session = AgentSession {
        id: VibexSessionId::new(),
        title: "Terminal session".into(),
        project_id: ProjectId::new(),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/tmp/vibex-terminal-session".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("claude").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 2,
        last_message_at_ms: 2,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Terminal,
        terminal: Some(Box::new(vibex_core::TerminalSessionFacts {
            activity: vibex_core::TerminalActivity::Working,
            source: vibex_core::TerminalActivitySource::Screen,
            observed_at_ms: 2,
            ..Default::default()
        })),
    };
    // The same lifecycle state with a new observation is news to the rows:
    // the Agent started working without the session row changing.
    let mut working = session.clone();
    working.terminal = Some(Box::new(vibex_core::TerminalSessionFacts {
        activity: vibex_core::TerminalActivity::Waiting,
        source: vibex_core::TerminalActivitySource::Screen,
        observed_at_ms: 3,
        ..Default::default()
    }));
    assert!(
        session_snapshot_sidebar_changed(Some(&session), &working),
        "an observation moved and the cached projection has to be rebuilt"
    );
    // A freshness-only tick is not shape: the cache must not be rebuilt by
    // every liveness observation.
    let mut heartbeat = working.clone();
    if let Some(facts) = heartbeat.terminal.as_mut() {
        facts.observed_at_ms = 4;
    }
    assert!(!session_snapshot_sidebar_changed(
        Some(&working),
        &heartbeat
    ));
    // A turn ending is shape even though the activity does not move: it is
    // the completion clock the unread mark is raised from.
    let mut completed = heartbeat.clone();
    if let Some(facts) = completed.terminal.as_mut() {
        facts.completed_at_ms = Some(9);
    }
    assert!(
        session_snapshot_sidebar_changed(Some(&heartbeat), &completed),
        "a finished terminal turn has to reach the row that badges it"
    );
    // The row itself resolves through the same projection, so the state it
    // paints is the Agent's activity rather than the open row.
    assert_eq!(session.display_state(), AgentSessionState::Running);
    session.state = AgentSessionState::Closed;
    assert_eq!(
        session.display_state(),
        AgentSessionState::Running,
        "a closed row whose Agent is observed working still reports the work"
    );
}

#[test]
fn background_session_events_do_not_repaint_the_selected_workbench() {
    let source = crate::app::app_source();
    let event_bridge = source
        .split_once("    fn attach_event_stream(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_overview("))
        .map(|(body, _)| body)
        .expect("desktop event bridge should remain inspectable");
    assert!(event_bridge.contains("mpsc::channel(RUNTIME_UI_SIGNAL_QUEUE_CAPACITY)"));
    assert!(event_bridge.contains("signal_tx.send(signal).await"));
    assert!(!event_bridge.contains("mpsc::unbounded_channel()"));
    assert!(event_bridge.contains("while signals.len() < RUNTIME_UI_SIGNAL_BATCH_LIMIT"));
    assert!(event_bridge.contains("drop(signal_rx);"));
    assert!(event_bridge.contains("signal_rx.try_recv()"));
    assert!(event_bridge.contains("this.apply_runtime_ui_signals(signals, cx)"));
    // Every batch's answer goes through the surface dispatcher; the shell
    // and the narrower boundaries are chosen there.
    assert!(event_bridge.contains("this.apply_runtime_ui_repaint(repaint, cx);"));
    let repaint_dispatch = source
        .split_once("    fn apply_runtime_ui_repaint(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_inline_sidebar("))
        .map(|(body, _)| body)
        .expect("repaint dispatch should remain inspectable");
    assert!(repaint_dispatch.contains("self.notify_timeline_surfaces(cx);"));
    assert!(repaint_dispatch.contains("self.notify_sidebar_surface(cx);"));
    assert!(repaint_dispatch.contains("cx.notify();"));

    let timeline_batch = source
        .split_once("    fn apply_live_timeline_batch(")
        .and_then(|(_, tail)| tail.split_once("\n    fn apply_desktop_event("))
        .map(|(body, _)| body)
        .expect("timeline event batching should remain inspectable");
    assert!(timeline_batch.contains("should_defer_timeline_streaming_work"));
    assert!(timeline_batch.contains("timeline_live_event_is_well_formed"));
    assert!(timeline_batch.contains("timeline_live_event_updates_sidebar_timestamp"));
    assert!(timeline_batch.contains("self.timeline.mark_lagged();"));
    assert!(timeline_batch.contains("self.defer_child_agent_timeline_events("));
    assert!(!timeline_batch.contains("cx.notify();"));
    // Events are grouped by session and applied to each session's own view.
    // Filtering them down to the selected session is what used to freeze
    // every non-focused pane.
    assert!(
        timeline_batch
            .contains("let mut batches = BTreeMap::<String, Vec<TimelineLiveEvent>>::new();")
    );
    // The ingest path swaps views without weighing them; the render pass
    // owns the budget.
    assert!(timeline_batch.contains("self.borrow_session_view_unweighed(&session_id)"));
    assert!(timeline_batch.contains("self.release_session_view_unweighed();"));
    assert!(
        timeline_batch
            .contains("self.apply_timeline_events_to_borrowed_view(&session_id, batch, cx)")
    );
    assert!(!timeline_batch.contains("event.session_id == selected_session_id"));

    let apply = source
        .split_once("    fn apply_timeline_events_to_borrowed_view(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Refetches one session's authoritative timeline")
        })
        .map(|(body, _)| body)
        .expect("per-session event application should remain inspectable");
    assert!(apply.contains("self.timeline.apply_live_batch(events)"));
    assert!(apply.contains("self.conversation_turns_cache"));

    let event_handler = source
        .split_once("    fn apply_desktop_event(")
        .and_then(|(_, tail)| tail.split_once("\n    fn rebuild_timeline_sizes("))
        .map(|(body, _)| body)
        .expect("desktop event handling should remain inspectable");
    assert!(event_handler.contains(") -> bool {"));
    assert!(event_handler.contains(".apply_live_timeline_batch(vec![event], cx).dirty"));
    assert!(!event_handler.contains("cx.notify();"));
}

#[test]
fn timeline_poll_reconciles_the_authoritative_session_snapshot() {
    let source = crate::app::app_source();
    let poll = source
        .split_once("    fn start_agent_poll(")
        .and_then(|(_, tail)| tail.split_once("\n    fn apply_live_timeline_batch("))
        .map(|(body, _)| body)
        .expect("agent timeline poll should remain inspectable");
    assert!(poll.contains("manager().get_session(&session_id).await"));
    assert!(poll.contains("AgentPollSignal::Session(session)"));

    let handler = source
        .split_once("AgentPollSignal::Session(session) => {")
        .and_then(|(_, tail)| {
            tail.split_once("\n                                AgentPollSignal::RuntimeSelection")
        })
        .map(|(body, _)| body)
        .expect("session snapshot signal handler should remain inspectable");
    assert!(handler.contains("this.upsert_session_snapshot(session)"));
    assert!(handler.contains("this.reconcile_sidebar_state()"));
    assert!(handler.contains("this.sync_auto_continue_for_session(&session_id, cx);"));
    assert!(handler.contains("selected_projection_changed"));
    assert!(handler.contains("this.refresh_last_timeline_size();"));
}

#[test]
fn timeline_virtual_rows_rebuild_when_turn_projection_count_changes() {
    assert!(!timeline_virtual_rows_need_rebuild(2, 2));
    assert!(timeline_virtual_rows_need_rebuild(2, 1));
    assert!(timeline_virtual_rows_need_rebuild(1, 2));

    let source = crate::app::app_source();
    let workbench = source
        .split_once("    fn render_agent_workbench(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    assert!(workbench.contains("timeline_virtual_rows_need_rebuild("));
    assert!(workbench.contains("self.rebuild_timeline_sizes();"));
}

#[test]
fn runtime_attachment_failure_is_a_nonfatal_background_warning() {
    assert_eq!(
        runtime_attachment_warning(Ok::<_, vibex_core::VibexError>(())),
        None
    );
    assert_eq!(
        runtime_attachment_warning::<()>(Err(vibex_core::VibexError::validation(
            "runtime_restore_failed",
            "runtime could not be restored",
        ))),
        Some("runtime_restore_failed: runtime could not be restored".into())
    );
}

#[test]
fn session_history_loading_does_not_wait_for_runtime_materialization() {
    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    let catalog = source
        .split_once("    fn load_agent_runtime_catalog(")
        .and_then(|(_, tail)| tail.split_once("\n    fn reconcile_new_session_runtime_selection("))
        .map(|(body, _)| body)
        .expect("runtime catalog loader should remain inspectable");
    let timeline = source
        .split_once("    fn load_agent_session_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_projection("))
        .map(|(body, _)| body)
        .expect("session timeline loader should remain inspectable");
    let projection = source
        .split_once("    fn load_agent_session_projection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_terminals("))
        .map(|(body, _)| body)
        .expect("session runtime projection should remain inspectable");
    let heartbeat = source
        .split_once("    fn start_runtime_heartbeat(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_agent_poll("))
        .map(|(body, _)| body)
        .expect("runtime heartbeat should remain inspectable");

    assert!(!overview.contains("runtime_catalog().list()"));
    assert!(!catalog.contains("runtime_catalog()"));
    assert!(catalog.contains("backend.agent().list_runtime_options().await"));
    assert!(timeline.contains("fetch_timeline_window_or_contiguous("));
    assert!(timeline.contains("fetch_timeline_tail("));
    assert!(timeline.contains("this.agent_loading = false"));
    assert!(!timeline.contains(".attach_runtime("));
    assert!(projection.contains(".get_selection_state("));
    assert!(!projection.contains("list_terminals("));
    assert!(heartbeat.contains(".attach_runtime("));
    assert!(heartbeat.contains("role: RuntimeLeaseRole::Viewer"));
    assert!(!heartbeat.contains("role: RuntimeLeaseRole::Owner"));
}

#[test]
fn startup_loading_overlay_waits_for_initial_session_history() {
    let source = crate::app::app_source();
    let startup_initializer = ["startup_loading:", " true"].concat();
    let startup_reopen_assignment = ["startup_loading", " = true"].concat();
    assert_eq!(source.matches(&startup_initializer).count(), 1);
    assert!(!source.contains(&startup_reopen_assignment));

    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    assert!(overview.contains("this.finish_startup_loading(cx);"));

    let timeline = source
        .split_once("    fn load_agent_session_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_projection("))
        .map(|(body, _)| body)
        .expect("session timeline loader should remain inspectable");
    let history_loaded = timeline
        .find("this.install_prepared_timeline(")
        .expect("authoritative session history should be installed");
    let release = timeline
        .rfind("this.finish_startup_loading(cx);")
        .expect("session history completion should release the startup overlay");
    assert!(history_loaded < release);

    let boot = source
        .split_once("    fn begin_runtime_start(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_startup_loading("))
        .map(|(body, _)| body)
        .expect("runtime startup should remain inspectable");
    assert!(boot.contains("self.finish_startup_loading(cx);"));
    assert!(boot.contains("this.finish_startup_loading(cx);"));

    // Both authorities reach Ready through an install path that restores
    // the Agent overview before it releases the startup overlay. A parked
    // embedded runtime is reinstalled without a boot, so the ordering
    // guard has to cover the install path rather than the boot path.
    for install in [
        "    fn install_local_runtime(",
        "    fn install_remote_client(",
    ] {
        let body = source
            .split_once(install)
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{install} should remain inspectable"));
        let ready = body
            .find("RuntimeStatus::Ready;")
            .unwrap_or_else(|| panic!("{install} should reach Ready"));
        let overview = body
            .find(".load_agent_overview(cx);")
            .unwrap_or_else(|| panic!("{install} should restore the agent overview"));
        let release = body
            .rfind(".finish_startup_loading(cx);")
            .unwrap_or_else(|| panic!("{install} should release the startup overlay"));
        assert!(
            ready < release,
            "{install} must reach Ready before releasing"
        );
        assert!(
            overview < release,
            "{install} must restore the agent overview before releasing the overlay"
        );
    }

    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(!selection.contains(&startup_reopen_assignment));
    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\npub fn bind_foundation_keys("))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(
        render.contains(
            "startup_loading_overlay(self.startup_loading_indicator_visible, window, cx)"
        )
    );
}

#[test]
fn desktop_boot_logs_runtime_and_ui_state_stage_boundaries() {
    let source = crate::app::app_source();
    let boot = source
        .split_once("    fn begin_runtime_start(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_startup_loading("))
        .map(|(body, _)| body)
        .expect("runtime startup should remain inspectable");

    assert!(boot.contains("stage=desktop_boot"));
    assert!(boot.contains("stage=ui_state_load"));
    assert!(boot.contains("Self::log_desktop_startup_stage_end(\"desktop_boot\""));
    assert!(boot.contains("Self::log_desktop_startup_stage_end(\"ui_state_load\""));
}

#[test]
fn startup_loading_indicator_is_delayed_briefly_and_keeps_window_chrome() {
    assert_eq!(STARTUP_LOADING_INDICATOR_DELAY, Duration::from_millis(600));
    assert_eq!(STARTUP_LOADING_MIN_DURATION, Duration::from_secs(1));
    let source = crate::app::app_source();
    let scheduler = source
        .split_once("    fn schedule_startup_loading_indicator(")
        .and_then(|(_, tail)| tail.split_once("\n    fn apply_loaded_ui_state("))
        .map(|(body, _)| body)
        .expect("startup loading-indicator scheduler should remain inspectable");
    assert!(scheduler.contains(".timer(STARTUP_LOADING_INDICATOR_DELAY)"));
    assert!(scheduler.contains("if this.startup_loading"));
    assert!(scheduler.contains("this.startup_loading_indicator_visible = true"));

    let overlay = source
        .split_once("fn startup_loading_overlay(")
        .and_then(|(_, tail)| tail.split_once("\nimpl Render for VibexWorkbench"))
        .map(|(body, _)| body)
        .expect("startup overlay should remain inspectable");
    assert!(overlay.contains("startup_loading_wordmark(show_loading_indicator, cx)"));
    assert!(overlay.contains("render_cover_window_chrome_strip("));
    assert!(overlay.contains("\"startup-loading-title-bar\""));
    assert!(overlay.contains("\"startup-loading-drag-region\""));
    // A wallpaper fades the theme's own page color so the image shows
    // through, which would make the first screen see-through as well: the
    // overlay paints the authored plate instead, and it is the window's
    // last cover, so nothing behind it keeps showing.
    assert!(overlay.contains("theme::page_plate(cx.theme().is_dark())"));
    assert!(overlay.contains(".bg(plate)"));

    let wordmark = source
        .split_once("fn startup_loading_wordmark(")
        .and_then(|(_, tail)| tail.split_once("\nfn startup_loading_overlay("))
        .map(|(body, _)| body)
        .expect("startup loading wordmark should remain inspectable");
    assert!(wordmark.contains("icons/vibex/vibex-mark.svg"));
    assert!(wordmark.contains(".children(\"ibex\".chars().enumerate()"));
    assert!(wordmark.contains("scan_position.map_or(glow"));
    assert!(wordmark.contains(".with_animation("));
    assert!(wordmark.contains("shimmer_scan_position(delta, 0.0, 1.0)"));
    assert!(!wordmark.contains("Spinner::new()"));
}

#[test]
fn startup_loading_release_waits_for_minimum_duration() {
    let source = crate::app::app_source();
    let release = source
        .split_once("    fn finish_startup_loading(")
        .and_then(|(_, tail)| tail.split_once("\n    fn schedule_startup_loading_indicator("))
        .map(|(body, _)| body)
        .expect("startup loading release should remain inspectable");

    assert!(release.contains("startup_loading_started_at.elapsed()"));
    assert!(release.contains("STARTUP_LOADING_MIN_DURATION"));
    assert!(release.contains("startup_loading_release_task"));
    assert!(release.contains("background_executor().timer(remaining)"));
}

#[test]
fn opaque_full_screen_covers_skip_mounting_hidden_workbench_shell() {
    let source = crate::app::app_source();
    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\nimpl VibexWorkbench"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");

    assert!(
        render.contains(
            "let opaque_cover_active = startup_loading.is_some() || onboarding_overlay.is_some();"
        ),
        "startup loading and onboarding both act as opaque full-screen covers"
    );
    assert!(
        render.contains("let content = (!opaque_cover_active).then("),
        "the hidden workbench shell must not mount under an opaque full-screen cover"
    );
    assert!(
        render.contains("let title_bar = (!opaque_cover_active).then("),
        "the hidden title bar must not mount under an opaque full-screen cover"
    );
}

#[test]
fn empty_restored_preview_is_not_opened_on_startup() {
    let mut state = DesktopUiStateV1::default();
    state.workbench.preview_visible = true;

    normalize_empty_preview_visibility(&mut state);

    assert!(!state.workbench.preview_visible);
}

#[test]
fn floating_preview_and_right_rail_overlays_are_mutually_exclusive() {
    assert_eq!(toggle_exclusive_overlay(false, true), (true, false));
    assert_eq!(toggle_exclusive_overlay(false, false), (true, false));
    assert_eq!(toggle_exclusive_overlay(true, false), (false, false));
    assert!(resolved_right_rail_overlay_open(false, true, false, false));
    assert!(!resolved_right_rail_overlay_open(true, true, false, false));
    assert!(!resolved_right_rail_overlay_open(false, true, false, true));
    assert!(!resolved_right_rail_overlay_open(false, true, true, false));
}

#[test]
fn the_preview_window_setting_and_the_panel_button_share_one_choice() {
    let general_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs");
    let page = general_ui
        .split_once("pub fn render_workbench_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_shortcuts_page("))
        .map(|(body, _)| body)
        .expect("the NSH workbench settings page should remain inspectable");
    assert!(page.contains("PreviewWindowMode::Inline"));
    assert!(page.contains("PreviewWindowMode::Window"));
    assert!(page.contains("SettingsCommand::SetPreviewWindowMode("));

    let source = crate::app::app_source();
    let prod = source
        .split_once("#[cfg(test)]\nmod tests")
        .map(|(head, _)| head)
        .unwrap_or(source);
    let handler = prod
        .split_once("SettingsCommand::SetPreviewWindowMode(mode) =>")
        .and_then(|(_, tail)| tail.split_once("SettingsCommand::SetWorkspaceStateScope("))
        .map(|(body, _)| body)
        .expect("SetPreviewWindowMode handler should remain inspectable");
    assert!(
        handler.contains("self.set_preview_window_mode(mode, cx)"),
        "the setting must route through FoundationSettings::set_preview_window_mode"
    );
    let setter = prod
        .rsplit_once("    fn set_preview_window_mode(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_workspace_state_scope("))
        .map(|(body, _)| body)
        .expect("FoundationSettings::set_preview_window_mode should remain inspectable");
    assert!(
        setter.contains("this.set_preview_window_mode(mode, cx)"),
        "the setting must reach the workbench, not only the settings snapshot"
    );

    // The panel header records the same choice, so the setting can never
    // disagree with where the panel just went.
    let button = source
        .split_once("    pub(crate) fn set_preview_window_detached(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records where the editor panel opens"))
        .map(|(body, _)| body)
        .expect("the panel button should remain inspectable");
    assert!(button.contains("self.set_preview_window_mode("));
    assert!(button.contains("PreviewWindowMode::Window"));
    assert!(button.contains("PreviewWindowMode::Inline"));

    // Opening the preview honors the choice, and closing the detached
    // window hands the panel back inline instead of popping straight out.
    let reveal = source
        .split_once("    pub(crate) fn reveal_code_preview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_code_preview_inline("))
        .map(|(body, _)| body)
        .expect("the reveal path should remain inspectable");
    assert!(reveal.contains("preview_window_mode.is_window()"));
    assert!(reveal.contains("self.detach_preview_window("));
    let hand_back = source
        .split_once("    fn handle_window_closed(")
        .and_then(|(_, tail)| tail.split_once("\n    fn activate_workbench_window("))
        .map(|(body, _)| body)
        .expect("the hand-back path should remain inspectable");
    assert!(
        hand_back.contains("preview_window_mode = PreviewWindowMode::Inline"),
        "a user close must return the panel inline for good"
    );
}

/// A file link opens its own tab before it raises the panel that hosts it.
///
/// The panel is one model, so a second link lands beside the first and
/// takes the front whether the panel was closed or already on screen. The
/// order is what a popped-out panel makes visible: the reveal is what
/// raises the host window, and a reveal that runs first raises a window
/// that still shows the previous file, so the click reads as spent.
/// [`VibexWorkbench::open_web_link`] already opens first and reveals
/// second; a file link follows the same order.
#[gpui::test]
fn a_file_link_opens_its_tab_while_the_editor_panel_is_already_open(cx: &mut TestAppContext) {
    struct LinkProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for LinkProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    let open_tabs = |workbench: &Entity<VibexWorkbench>, cx: &VisualTestContext| {
        workbench.read_with(cx, |workbench, cx| {
            let preview = &workbench.code_workbench.read(cx).preview;
            (
                preview.tabs.keys().cloned().collect::<Vec<_>>(),
                preview
                    .active_tab_id(&preview.focused_pane_id)
                    .map(str::to_string),
            )
        })
    };

    for panel_open in [false, true] {
        cx.update(gpui_component::init);
        let (probe, cx) = cx.add_window_view(|window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.appearance.locale = LocaleMode::En;
            ui_state.workbench.preview_visible = panel_open;
            let workbench =
                cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
            LinkProbe { workbench }
        });
        let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

        workbench.update_in(cx, |workbench, window, cx| {
            workbench.open_markdown_link("src/first.rs", "", window, cx);
        });
        cx.run_until_parked();
        let (tabs, active) = open_tabs(&workbench, cx);
        assert_eq!(
            tabs,
            vec!["file:src/first.rs".to_string()],
            "the first link opens its file (panel_open={panel_open})"
        );
        assert_eq!(active.as_deref(), Some("file:src/first.rs"));

        // The panel is on screen now either way; the second link has to
        // land beside the first one instead of being swallowed by it.
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.open_markdown_link("src/second.rs", "", window, cx);
        });
        cx.run_until_parked();
        let (tabs, active) = open_tabs(&workbench, cx);
        assert_eq!(
            tabs,
            vec![
                "file:src/first.rs".to_string(),
                "file:src/second.rs".to_string()
            ],
            "a link opens a tab while the panel is already up (panel_open={panel_open})"
        );
        assert_eq!(
            active.as_deref(),
            Some("file:src/second.rs"),
            "the file behind the link comes to the front (panel_open={panel_open})"
        );
    }

    // The click only reaches a panel that is brought forward *after* the
    // tab exists. Revealing first raises the host around whatever it was
    // already showing — in the popped-out window that is the whole of what
    // the raise does, so the file behind the link never comes forward.
    let source = crate::app::app_source();
    let body = |name: &str, next: &str| {
        source
            .split_once(&format!("    fn {name}("))
            .and_then(|(_, tail)| tail.split_once(&format!("\n    {next}")))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{name} should remain inspectable"))
    };
    let open_code_file = body("open_code_file", "fn open_code_file_at_line(");
    assert!(
        open_code_file.contains("self.open_code_file_at_line(path, None, window, cx)"),
        "open_code_file should delegate through open_code_file_at_line"
    );
    let open_file = body(
        "open_code_file_at_line",
        "fn composer_attachment_workspace_root(",
    );
    let dir_checked = open_file
        .find("workbench.try_reveal_directory(")
        .expect("a directory link must check for directory reveal first");
    let dir_revealed = open_file
        .find("self.reveal_file_in_right_rail(cx)")
        .expect("a directory link must open the right-rail Files panel");
    let opened = open_file
        .find("workbench.open_file_at_line(")
        .expect("the link has to open its file");
    let revealed = open_file
        .find("self.reveal_code_preview(cx)")
        .expect("the link has to bring the panel forward");
    assert!(
        dir_checked < dir_revealed && dir_revealed < opened && opened < revealed,
        "directories reveal in the Files right rail before any editor tab or preview panel opens"
    );
    let open_web = body("open_web_link", "fn open_composer_token_reference(");
    let web_opened = open_web
        .find("workbench.open_web_link(")
        .expect("a web link opens its page");
    let web_revealed = open_web
        .find("self.reveal_code_preview(cx)")
        .expect("a web link brings the panel forward");
    assert!(
        web_opened < web_revealed,
        "a web link already opens before it reveals; a file link works the same way"
    );
}

#[test]
fn preview_fullscreen_keeps_the_sidebar_and_the_right_rail() {
    let source = crate::app::app_source();
    let shell = source
        .split_once("    fn render_shell(")
        .and_then(|(_, tail)| tail.split_once("\nfn preview_panel_placement("))
        .map(|(body, _)| body)
        .expect("shell should remain inspectable");

    // The panel grows inside the workbench column, where the sidebar and
    // the rail are siblings, instead of being drawn over the whole shell.
    assert!(
        shell.contains("let page_in_panel_slot = preview_fullscreen && preview_docked;"),
        "full screen should be drawn by the panel's own docked slot"
    );
    assert!(
        shell.contains("} else if preview_fullscreen && !preview_docked {"),
        "a shell that docks no panels should still host the panel in the column"
    );
    assert!(
        !shell.contains(".when(placement.fullscreen"),
        "full screen must not cover the shell: the sidebar and the rail stay visible"
    );

    // The rail keeps its column and its activity bar while the preview is
    // full screen, so the panel never takes the file and Git context away.
    let right_rail_docked = shell
        .split_once("let right_rail_docked =")
        .and_then(|(_, tail)| tail.split_once(';'))
        .map(|(body, _)| body)
        .expect("the docked rail decision should remain inspectable");
    assert!(
        !right_rail_docked.contains("preview_fullscreen"),
        "the docked rail must survive preview full screen"
    );
    assert!(
        shell.contains(
            "if agent_open && !unified_right_style {\n            shell = shell.child(self.render_right_rail_activity_bar("
        ),
        "the activity bar must survive preview full screen"
    );

    // The workbench column keeps its own chrome reservation.
    assert!(shell.contains(".pt(px(TITLE_BAR_HEIGHT))"));
}

/// The reward of a won encounter is wired into the session surface exactly
/// where a reader sees it: a lane floating over the timeline above the
/// composer of the Agent that owns it, painted over the follow-the-agent
/// button the timeline mounts at its own bottom, and a duel that covers the
/// session page rather than the whole window.
#[test]
fn the_session_composer_carries_a_won_companion_reward() {
    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("the composer should remain inspectable");
    assert!(
        composer.contains("crate::arena::companion_lane("),
        "the composer mounts the companion lane"
    );
    assert!(
        composer.contains("self.ui_state.arena.is_unlocked(key)"),
        "the lane is only mounted for an unlocked guardian"
    );
    assert!(
        composer.contains("crate::arena::reward_key(selection.agent_id.as_str())"),
        "the companion follows the Agent the composer renders"
    );
    // The lane is a layer above the composer, not a row of it: the strip it
    // takes belongs to the timeline, which used to lose its full height to
    // a reserved row of the composer column.
    let mount = composer
        .split_once(".when_some(composer_companion, |this, companion| {")
        .and_then(|(_, tail)| tail.split_once(".when_some(self.agent_error.clone()"))
        .map(|(body, _)| body)
        .expect("the companion mount should remain inspectable");
    assert!(
        mount.contains(".absolute()") && mount.contains(".bottom_full()"),
        "the lane is anchored above the composer's own top edge"
    );
    assert!(
        mount.contains(".px(px(companion_inset))"),
        "the floating lane keeps the timeline's content spine"
    );
    assert!(
        mount.contains("if composer_is_expanded {"),
        "a composer expanded over the whole page has no timeline to float over"
    );

    // Painting follows the workbench's own order, so the lane rides over
    // the follow-the-agent button only because the composer is stacked
    // after the column that mounts that button.
    let workbench = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("the workbench should remain inspectable");
    let bottom_control = workbench
        .find(".when_some(timeline_bottom_control, |this, control| this.child(control))")
        .expect("the timeline still mounts its follow-the-agent control");
    let composer_row = workbench
        .find(".when_some(composer, |this, composer| this.child(composer))")
        .expect("the workbench still stacks its composer under the timeline");
    assert!(
        bottom_control < composer_row,
        "the floating lane paints with the composer, over the timeline's own bottom control"
    );

    let page = source
        .split_once("    fn render_column_page(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_shell("))
        .map(|(body, _)| body)
        .expect("the column page should remain inspectable");
    assert!(
        page.contains("crate::arena::session_surface(&self.session_companion, page, cx)"),
        "a duel opened from the composer covers the session page"
    );

    let unlock_sig = source
        .split_once("fn unlock_companion(")
        .and_then(|(_, tail)| tail.split_once(')'))
        .map(|(params, _)| params)
        .expect("unlock_companion signature should remain inspectable");
    assert!(
        unlock_sig.contains("&mut self")
            && unlock_sig.contains("guardian: &str")
            && unlock_sig.contains("clear_ms: u64")
            && unlock_sig.contains("cx: &mut Context<Self>"),
        "a victory is recorded through one unlock path"
    );
    assert!(
        source.contains("this.unlock_companion(event.key, event.clear_ms, cx)"),
        "both duel surfaces report their victories, and their clear times"
    );
    assert!(
        composer.contains("self.ui_state.arena.best_time(key)")
            && composer.contains("companion_best,"),
        "a duel opened over a session shows the same pace to beat as the home page"
    );
}

/// The full screen flip is a sweep, not an open or a close: the panel keeps
/// its docked slot and its right edge, so its seam is the only thing that
/// travels. Expanding reads right-to-left, collapsing left-to-right, and the
/// column it passes keeps its own width underneath so nothing reflows.
#[test]
fn preview_fullscreen_sweeps_the_docked_slot_right_to_left() {
    let source = crate::app::app_source();
    let shell = source
        .split_once("    fn render_shell(")
        .and_then(|(_, tail)| tail.split_once("\nfn preview_panel_placement("))
        .map(|(body, _)| body)
        .expect("shell should remain inspectable");
    let sweep = shell
        .split_once("        let column_width = (workbench_column_width(")
        .and_then(|(_, tail)| {
            tail.split_once("\n        let inline_sidebar = self.render_inline_sidebar(")
        })
        .map(|(body, _)| body)
        .expect("the full screen sweep should remain inspectable");

    // The full screen width is the panel's docked slot plus the whole
    // column, and the flip hands that width to the panel's own animation.
    assert!(sweep.contains("let preview_sweep = std::mem::take("));
    assert!(sweep.contains("column_width + preview_width"));
    assert!(sweep.contains("preview_sweep,"));
    assert!(
        sweep.contains("preview_fullscreen && preview_docked"),
        "only a docked panel has a slot to sweep"
    );

    // The column steps out of the row while the panel's slot owns it, and
    // the page the editor passes rides with that slot.
    assert!(shell.contains(".when(page_in_panel_slot, |this| this.flex_none().w(px(0.0)))"));
    assert!(shell.contains("swept_page = Some(self.render_column_page(cx));"));
    assert!(shell.contains("Self::render_fullscreen_side_panel("));

    let host = source
        .split_once("    fn render_fullscreen_side_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_column_page("))
        .map(|(body, _)| body)
        .expect("the full screen host should remain inspectable");
    // The seam is an inset that sweeps to zero, and the page stays at the
    // width the column had before the sweep started.
    assert!(host.contains("(animation_state.target_value - animation_state.from_value)"));
    assert!(host.contains(".slide_x(px(seam), px(0.0))"));
    assert!(host.contains("seam_element.left(px(0.0))"));
    assert!(host.contains(".w(px(seam))"));
    // The panel itself is pinned at the far end's width: the seam travels
    // over it instead of the editor reflowing on every frame.
    assert!(host.contains("let panel_width = animation_state.target_value;"));
    assert!(host.contains(".w(px(panel_width))"));
}

/// A flip has to reach the animation as a sweep even though the panel's open
/// state never changed, and the travel has to end on its own so the page
/// underneath can be dropped once the seam has landed.
#[test]
fn the_fullscreen_flip_arms_a_sweep_that_settles() {
    let source = crate::app::app_source();
    let layout_changed = source
        .split_once("CodeWorkbenchEvent::LayoutChanged { fullscreen } => {")
        .and_then(|(_, tail)| {
            tail.split_once("CodeWorkbenchEvent::BrowserCaptureQualityChanged(quality)")
        })
        .map(|(body, _)| body)
        .expect("the full screen event should remain inspectable");
    assert!(layout_changed.contains("this.preview_fullscreen_sweep = true;"));

    let dock = source
        .split_once("    fn update_docked_panel_animation(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_docked_side_panel("))
        .map(|(body, _)| body)
        .expect("the dock animation should remain inspectable");
    assert!(
        dock.contains("toggling || sweep"),
        "a sweep has to tween even when the open state did not change"
    );
    assert!(dock.contains("state.schedule_settle()"));
    assert!(dock.contains("state.finish_settle(settle_request)"));
}

/// The travel is a width question, and a settled pane must not read as a
/// travelling one: the page under the seam is drawn from that answer.
#[test]
fn a_pane_travels_only_until_its_tween_lands() {
    let mut state = SidebarAnimationState::new(320.0, 0.0, true);
    assert!(!state.is_travelling());
    assert_eq!(state.schedule_settle(), None);

    state.from_value = 0.0;
    assert!(state.is_travelling());
    let request = state
        .schedule_settle()
        .expect("a travelling pane should ask for its landing");
    assert_eq!(
        state.schedule_settle(),
        None,
        "one landing per tween: a second request would only fight the first"
    );
    assert!(state.finish_settle(request));
    assert_eq!(state.from_value, state.target_value);
    assert!(!state.is_travelling());

    // A tween that starts while one is still travelling answers the old
    // timer with a request the new tween does not own.
    state.from_value = 0.0;
    let stale = state
        .schedule_settle()
        .expect("the reopened tween should ask for its own landing");
    state.update_target(0.0, 0.0, false, true);
    assert!(!state.finish_settle(stale));
    assert!(state.is_travelling());
}

#[test]
fn the_fullscreen_sweep_only_takes_the_columns_beside_it() {
    // The panel's slot plus the column it sweeps is everything between the
    // sidebar and the rail, so the rail and the activity bar stay put.
    assert_eq!(
        workbench_column_width(1600, Some(280.0), Some(600.0), Some(300.0), true),
        1600.0 - 280.0 - 600.0 - 300.0 - RIGHT_ACTIVITY_BAR_WIDTH
    );
    // A collapsed sidebar, a closed rail, and no activity bar each hand
    // their width back to the column.
    assert_eq!(
        workbench_column_width(1600, None, Some(600.0), None, false),
        1000.0
    );
    // A shell narrower than its own columns keeps a zero-width column
    // rather than a negative one.
    assert_eq!(
        workbench_column_width(400, Some(280.0), Some(600.0), None, true),
        0.0
    );
}

#[test]
fn detached_preview_panel_is_drawn_by_its_window_only() {
    let placement = preview_panel_placement(true, true, true, true, true, true);

    assert_eq!(placement, PreviewPanelPlacement::default());
    assert!(!placement.docked && !placement.overlay && !placement.fullscreen);
}

#[test]
fn inline_preview_panel_keeps_its_docked_overlay_and_fullscreen_modes() {
    assert_eq!(
        preview_panel_placement(false, true, true, true, false, false),
        PreviewPanelPlacement {
            docked: true,
            overlay: false,
            fullscreen: false,
        }
    );
    assert_eq!(
        preview_panel_placement(false, true, false, true, true, false),
        PreviewPanelPlacement {
            docked: false,
            overlay: true,
            fullscreen: false,
        }
    );
    // Full screen keeps the docked slot as the panel's host, so the panel
    // never changes hands mid-sweep.
    assert_eq!(
        preview_panel_placement(false, true, true, true, false, true),
        PreviewPanelPlacement {
            docked: true,
            overlay: false,
            fullscreen: true,
        }
    );
    // A compact shell draws no docked slot, so its full screen panel is
    // hosted by the column instead.
    assert_eq!(
        preview_panel_placement(false, true, false, true, true, true),
        PreviewPanelPlacement {
            docked: false,
            overlay: false,
            fullscreen: true,
        }
    );
    // A panel that is not open or another workbench tab keeps the
    // workbench column clear.
    assert_eq!(
        preview_panel_placement(false, true, true, false, false, false),
        PreviewPanelPlacement::default()
    );
    assert_eq!(
        preview_panel_placement(false, false, true, true, true, true),
        PreviewPanelPlacement::default()
    );
}

#[gpui::test]
fn new_session_home_starts_with_activity_bar_only_and_expands_on_demand(cx: &mut TestAppContext) {
    struct NewSessionRightRailProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for NewSessionRightRailProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let window = cx.open_window(gpui::size(px(1_440.0), px(900.0)), |window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.workbench.right_rail_visible = true;
        ui_state.workbench.preview_visible = true;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        NewSessionRightRailProbe { workbench }
    });
    cx.run_until_parked();
    let probe = window.root(cx).expect("probe root");
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

    let git_project_id = ProjectId::parse("project_git_home").unwrap();
    let git_workspace_id = WorkspaceId::parse("workspace_git_home").unwrap();
    let plain_project_id = ProjectId::parse("project_plain_home").unwrap();
    let plain_workspace_id = WorkspaceId::parse("workspace_plain_home").unwrap();

    let _ = window.update(cx, |_, window, cx| {
        workbench.update(cx, |this, cx| {
            this.runtime_status = RuntimeStatus::Ready;
            this.startup_loading = false;
            this.onboarding.open = false;
            this.last_visibility = WorkbenchVisibility::resolve(1_440, 900);
            this.workspaces = vec![
                (
                    ProjectRecord {
                        id: git_project_id.clone(),
                        name: "git-repo".to_string(),
                        root_path: "/workspace/git-repo".to_string(),
                        created_at_ms: 1,
                        updated_at_ms: 1,
                    },
                    WorkspaceRecord {
                        id: git_workspace_id.clone(),
                        project_id: git_project_id.clone(),
                        root_path: "/workspace/git-repo".to_string(),
                        mode: WorkspaceMode::CurrentCheckout,
                        created_at_ms: 1,
                        updated_at_ms: 1,
                    },
                ),
                (
                    ProjectRecord {
                        id: plain_project_id.clone(),
                        name: "plain-dir".to_string(),
                        root_path: "/workspace/plain-dir".to_string(),
                        created_at_ms: 2,
                        updated_at_ms: 2,
                    },
                    WorkspaceRecord {
                        id: plain_workspace_id.clone(),
                        project_id: plain_project_id.clone(),
                        root_path: "/workspace/plain-dir".to_string(),
                        mode: WorkspaceMode::CurrentCheckout,
                        created_at_ms: 2,
                        updated_at_ms: 2,
                    },
                ),
            ];
            this.workspace_contexts.insert(
                git_workspace_id.as_str().to_string(),
                WorkspaceContextProjection {
                    project_id: git_project_id.clone(),
                    project_name: "git-repo".to_string(),
                    workspace_id: git_workspace_id.clone(),
                    workspace_mode: WorkspaceMode::CurrentCheckout,
                    workspace_root: "/workspace/git-repo".to_string(),
                    branch: Some("main".to_string()),
                    managed_worktree_id: None,
                    git_available: true,
                    git_dirty: false,
                    worktree_lifecycle_state: None,
                },
            );
            this.workspace_contexts.insert(
                plain_workspace_id.as_str().to_string(),
                WorkspaceContextProjection {
                    project_id: plain_project_id.clone(),
                    project_name: "plain-dir".to_string(),
                    workspace_id: plain_workspace_id.clone(),
                    workspace_mode: WorkspaceMode::CurrentCheckout,
                    workspace_root: "/workspace/plain-dir".to_string(),
                    branch: None,
                    managed_worktree_id: None,
                    git_available: false,
                    git_dirty: false,
                    worktree_lifecycle_state: None,
                },
            );

            // Entering New Session home collapses both right panels by
            // default so only the slim activity bar shows, while keeping
            // the persisted session visibility untouched.
            this.ui_state.workbench.right_rail_visible = true;
            this.ui_state.workbench.preview_visible = true;
            this.open_new_session(
                Some(NewSessionOpenTarget::Project(git_project_id.clone())),
                window,
                cx,
            );
            assert!(this.new_session_open);
            assert!(!this.right_rail_panel_open());
            assert!(!this.preview_panel_open());
            assert!(!this.code_side_chat_supported);
            assert!(this.ui_state.workbench.right_rail_visible);
            assert!(this.ui_state.workbench.preview_visible);
            assert!(this.selected_session_supports_git());
            // Even with no selected session yet, creating a preview
            // terminal resolves the New Session home's selected workspace.
            assert!(this.selected_session_id.is_none());
            assert_eq!(
                this.preview_terminal_target(),
                Some((
                    git_workspace_id.clone(),
                    "/workspace/git-repo".to_string(),
                    WorkspaceMode::CurrentCheckout,
                    git_project_id.clone(),
                ))
            );

            // Pressing ToggleRightRail expands and collapses the rail on
            // New Session home without clobbering persisted layout flags.
            this.toggle_right_rail(cx);
            assert!(this.right_rail_panel_open());
            assert!(this.new_session_right_rail_open);
            this.toggle_right_rail(cx);
            assert!(!this.right_rail_panel_open());
            assert!(this.ui_state.workbench.right_rail_visible);

            // Opening Git then switching to a non-Git project falls back
            // to Files; switching to Temporary Session clears the target.
            this.open_right_rail_mode(RightRailMode::Git, cx);
            assert!(this.right_rail_panel_open());
            assert_eq!(this.right_rail_mode, RightRailMode::Git);
            this.select_new_session_target(
                NewSessionOpenTarget::Project(plain_project_id.clone()),
                window,
                cx,
            );
            assert!(!this.selected_session_supports_git());
            assert_eq!(this.right_rail_mode, RightRailMode::Files);
            assert!(this.right_rail_panel_open());
            assert_eq!(
                this.preview_terminal_target(),
                Some((
                    plain_workspace_id.clone(),
                    "/workspace/plain-dir".to_string(),
                    WorkspaceMode::CurrentCheckout,
                    plain_project_id.clone(),
                ))
            );

            // Opening and closing preview on New Session home stays
            // ephemeral and does not mutate persisted `preview_visible`.
            this.reveal_code_preview(cx);
            assert!(this.preview_panel_open());
            assert!(this.new_session_preview_open);
            this.collapse_code_preview(cx);
            assert!(!this.preview_panel_open());
            assert!(this.ui_state.workbench.preview_visible);

            this.choose_temporary_new_session(window, cx);
            assert!(this.new_session_target_workspace().is_none());
            assert!(this.preview_terminal_target().is_none());
            assert!(!this.selected_session_supports_git());
        });
    });
}

#[test]
fn new_session_home_keeps_right_rail_without_session_only_activities() {
    let source = crate::app::app_source();
    let activity_bar = source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management("))
        .map(|(body, _)| body)
        .expect("right rail activity renderer should remain inspectable");
    assert!(activity_bar.contains("let child_agents_available = !self.new_session_open"));
    assert!(activity_bar.contains("let side_chat_session_id = (!self.new_session_open)"));
    assert!(activity_bar.contains("let computer_available = !self.new_session_open"));
    assert!(
        activity_bar.contains(
            "!self.new_session_open && self.selected_session_phone_device_id().is_some()"
        )
    );

    let new_session_panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new session panel renderer should remain inspectable");
    assert!(
        new_session_panel.contains("composer_runtime_controls_are_compact(column_width)"),
        "new session controls should adapt to the remaining column width when right panels expand"
    );
}

#[test]
fn floating_sidebar_matches_tauri_width_cap() {
    assert_eq!(sidebar_floating_width(1_200), 320.0);
    assert!((sidebar_floating_width(360) - 316.8).abs() < f32::EPSILON * 8.0);
}

#[gpui::test]
fn docking_a_preview_window_does_not_hand_the_panel_back_to_a_live_owner(cx: &mut TestAppContext) {
    // The window-closed observer fires from inside the window teardown that
    // `remove_window` performs, so a hand-back that updates the owner there
    // panics on the owner's live lease. This is the regression the dock and
    // close paths hit.
    let closing = Rc::new(Cell::new(None));
    let removal_returned = Rc::new(Cell::new(false));
    let hand_backs = Rc::new(Cell::new(0));
    let saw_removal_return = Rc::new(Cell::new(false));
    let owner = cx.update(|cx| {
        cx.new(|_| {
            PreviewWindowCloseProbe::new(
                closing.clone(),
                removal_returned.clone(),
                hand_backs.clone(),
                saw_removal_return.clone(),
            )
        })
    });
    let _subscription = cx.update(|cx| observe_probe_window_close(&owner, cx));

    let window = cx.add_window(|_, _| {
        PreviewWindowCloseProbe::new(
            closing.clone(),
            removal_returned.clone(),
            hand_backs.clone(),
            saw_removal_return.clone(),
        )
    });
    let handle: AnyWindowHandle = window.into();

    cx.update(|cx| {
        owner.update(cx, |owner, cx| owner.close_owned_window(handle, cx));
        removal_returned.set(true);
    });
    cx.run_until_parked();

    assert_eq!(
        hand_backs.get(),
        0,
        "the owner's own close must not schedule a hand-back"
    );
}

#[gpui::test]
fn a_window_closed_by_the_user_hands_the_panel_back_after_the_teardown_returns(
    cx: &mut TestAppContext,
) {
    let closing = Rc::new(Cell::new(None));
    let removal_returned = Rc::new(Cell::new(false));
    let hand_backs = Rc::new(Cell::new(0));
    let saw_removal_return = Rc::new(Cell::new(false));
    let owner = cx.update(|cx| {
        cx.new(|_| {
            PreviewWindowCloseProbe::new(
                closing.clone(),
                removal_returned.clone(),
                hand_backs.clone(),
                saw_removal_return.clone(),
            )
        })
    });
    let _subscription = cx.update(|cx| observe_probe_window_close(&owner, cx));

    let window = cx.add_window(|_, _| {
        PreviewWindowCloseProbe::new(
            closing.clone(),
            removal_returned.clone(),
            hand_backs.clone(),
            saw_removal_return.clone(),
        )
    });
    let handle: AnyWindowHandle = window.into();

    // A close the owner did not start is the one that has to bring the
    // panel back, and it must wait for the teardown to finish first.
    cx.update(|cx| {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        removal_returned.set(true);
    });
    cx.run_until_parked();

    assert_eq!(hand_backs.get(), 1);
    assert!(
        saw_removal_return.get(),
        "the hand-back must run after the window teardown has returned"
    );
}

#[gpui::test]
fn preview_window_activation_paths_defer_until_workbench_update_returns(cx: &mut TestAppContext) {
    struct EmptyWindowView;

    impl Render for EmptyWindowView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let slot = Rc::new(RefCell::new(None));
    let main_window = cx.add_window(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let main_handle: AnyWindowHandle = main_window.into();
    let workbench = slot
        .borrow_mut()
        .take()
        .expect("main window should construct VibexWorkbench");
    let detached_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();

    cx.update(|cx| {
        let _ = main_handle.update(cx, |_, window, _| window.activate_window());
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.active_window()), Some(main_handle));

    // Re-detaching when a detached preview window already exists must defer
    // raising that window until VibexWorkbench's borrow ends.
    let mut active_during_detach = None;
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.preview_window = Some(detached_handle);
            workbench.detach_preview_window(main_handle, cx);
            active_during_detach = cx.active_window();
        });
    });
    assert_eq!(
        active_during_detach,
        Some(main_handle),
        "detach_preview_window must not activate the existing preview window while VibexWorkbench is leased"
    );
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        Some(detached_handle),
        "detach_preview_window must activate the existing preview window once the update finishes"
    );
    cx.run_until_parked();

    // Docking back from an active detached preview window must defer both
    // closing the detached window and raising the main window, then finish both
    // cleanly once the update returns.
    let mut active_during_dock = None;
    let mut detached_present_during_dock = false;
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.dock_preview_window(cx);
            active_during_dock = cx.active_window();
            detached_present_during_dock = cx.windows().contains(&detached_handle);
        });
    });
    assert_eq!(
        active_during_dock,
        Some(detached_handle),
        "dock_preview_window must not activate the main window while VibexWorkbench is leased"
    );
    assert!(
        detached_present_during_dock,
        "dock_preview_window must defer removing the detached window until VibexWorkbench's lease ends"
    );
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        Some(main_handle),
        "dock_preview_window must activate the main window once the update finishes"
    );
    assert!(
        !cx.update(|cx| cx.windows().contains(&detached_handle)),
        "dock_preview_window must close the detached window once the update finishes"
    );
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workbench.read(cx).preview_window), None);
    assert!(cx.read(|cx| workbench.read(cx).code_preview_visible));

    // Stale main window handles are still cleared when activating the workbench.
    let stale_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
    cx.update(|cx| {
        let _ = stale_handle.update(cx, |_, window, _| window.remove_window());
    });
    cx.run_until_parked();
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.window_handle = Some(stale_handle);
            workbench.activate_workbench_window(cx);
        });
    });
    assert_eq!(
        cx.read(|cx| workbench.read(cx).window_handle),
        None,
        "activate_workbench_window must clear a stale window handle"
    );
}

#[gpui::test]
fn phone_panel_activation_defers_live_window_and_clears_stale_handle(cx: &mut TestAppContext) {
    struct EmptyWindowView;

    impl Render for EmptyWindowView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let slot = Rc::new(RefCell::new(None));
    let main_window = cx.add_window(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.phone.live_preview_enabled = true;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let main_handle: AnyWindowHandle = main_window.into();
    let workbench = slot
        .borrow_mut()
        .take()
        .expect("main window should construct VibexWorkbench");
    let phone_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();

    cx.update(|cx| {
        let _ = main_handle.update(cx, |_, window, _| window.activate_window());
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| cx.active_window()), Some(main_handle));

    // Re-opening the same live phone panel must defer window activation.
    let mut active_during_open = None;
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.phone_panel.window = Some(phone_handle);
            workbench.phone_panel.device_id = Some("dev-1".to_string());
            workbench.phone_panel.open_mode = Some(ComputerPanelMode::Floating);
            workbench.open_phone_panel_in(
                "dev-1".to_string(),
                ComputerPanelMode::Floating,
                false,
                cx,
            );
            active_during_open = cx.active_window();
        });
    });
    assert_eq!(
        active_during_open,
        Some(main_handle),
        "open_phone_panel_in must not activate the phone window while VibexWorkbench is leased"
    );
    assert_eq!(
        cx.update(|cx| cx.active_window()),
        Some(phone_handle),
        "open_phone_panel_in must activate the live phone window once the update finishes"
    );
    cx.run_until_parked();

    // A phone panel handle whose window already closed clears its stale state.
    cx.update(|cx| {
        let _ = phone_handle.update(cx, |_, window, _| window.remove_window());
    });
    cx.run_until_parked();
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.open_phone_panel_in(
                "dev-1".to_string(),
                ComputerPanelMode::Floating,
                false,
                cx,
            );
        });
    });
    cx.read(|cx| {
        let phone = &workbench.read(cx).phone_panel;
        assert_eq!(phone.window, None);
        assert_eq!(phone.device_id, None);
        assert_eq!(phone.open_mode, None);
    });

    // If the window closes after scheduling but before the deferred activation
    // runs, the deferred fallback must still clear the stale handle cleanly.
    let racing_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.phone_panel.window = Some(racing_handle);
            workbench.phone_panel.device_id = Some("dev-2".to_string());
            workbench.phone_panel.open_mode = Some(ComputerPanelMode::Floating);
            cx.defer(move |cx| {
                let _ = racing_handle.update(cx, |_, window, _| window.remove_window());
            });
            workbench.open_phone_panel_in(
                "dev-2".to_string(),
                ComputerPanelMode::Floating,
                false,
                cx,
            );
        });
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let phone = &workbench.read(cx).phone_panel;
        assert_eq!(phone.window, None);
        assert_eq!(phone.device_id, None);
        assert_eq!(phone.open_mode, None);
    });
}

#[gpui::test]
fn floating_window_removal_paths_defer_until_workbench_update_returns(cx: &mut TestAppContext) {
    struct EmptyWindowView;

    impl Render for EmptyWindowView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let slot = Rc::new(RefCell::new(None));
    let _main_window = cx.add_window(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.phone.live_preview_enabled = true;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = slot
        .borrow_mut()
        .take()
        .expect("main window should construct VibexWorkbench");

    let phone_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
    let bot_overlay_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
    let plugin_single_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
    let plugin_authority_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
    let watched_ids = [
        phone_handle.window_id(),
        bot_overlay_handle.window_id(),
        plugin_single_handle.window_id(),
        plugin_authority_handle.window_id(),
    ];

    // Touching `workbench` synchronously inside `on_window_closed` exercises
    // the exact double-lease failure mode if any removal runs inline.
    let closed_with_free_workbench = Rc::new(Cell::new(0usize));
    let closed_counter = closed_with_free_workbench.clone();
    let workbench_for_close = workbench.clone();
    let _close_probe = cx.update(|cx| {
        cx.on_window_closed(move |cx, window_id| {
            if watched_ids.contains(&window_id) {
                workbench_for_close.update(cx, |_, _| {
                    closed_counter.set(closed_counter.get() + 1);
                });
            }
        })
    });

    // 1. Replacing an existing phone window in `open_phone_panel_in`.
    let mut phone_present_during_update = false;
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.phone_panel.window = Some(phone_handle);
            workbench.phone_panel.device_id = Some("dev-1".to_string());
            workbench.phone_panel.open_mode = Some(ComputerPanelMode::Floating);
            workbench.open_phone_panel_in("dev-1".to_string(), ComputerPanelMode::Window, true, cx);
            phone_present_during_update = cx.windows().contains(&phone_handle);
        });
    });
    assert!(phone_present_during_update);
    assert!(!cx.update(|cx| cx.windows().contains(&phone_handle)));
    assert_eq!(cx.read(|cx| workbench.read(cx).phone_panel.window), None);

    // 2. Stopping Bot Live Co-Pilot and tearing down its overlay window.
    let mut overlay_present_during_update = false;
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.bot_live_overlay_window = Some(bot_overlay_handle);
            workbench.stop_bot_live_copilot_from_ui(cx);
            overlay_present_during_update = cx.windows().contains(&bot_overlay_handle);
        });
    });
    assert!(overlay_present_during_update);
    assert!(!cx.update(|cx| cx.windows().contains(&bot_overlay_handle)));
    assert_eq!(
        cx.read(|cx| workbench.read(cx).bot_live_overlay_window),
        None
    );

    // 3. Disposing one plugin floating window and clearing the rest on authority switch.
    let plugin_id = vibex_core::PluginId::parse("demo.plugin").expect("valid plugin id");
    let key_single = crate::plugin_slots::PluginSlotKey::new(plugin_id.clone(), "panel-a");
    let key_authority = crate::plugin_slots::PluginSlotKey::new(plugin_id, "panel-b");
    let mut plugin_single_present = false;
    let mut plugin_authority_present = false;
    cx.update(|cx| {
        workbench.update(cx, |workbench, cx| {
            workbench
                .plugin_slots
                .floating_windows
                .insert(key_single.clone(), plugin_single_handle);
            workbench
                .plugin_slots
                .floating_windows
                .insert(key_authority.clone(), plugin_authority_handle);

            workbench.plugin_slots.dispose_slot_mount(&key_single, cx);
            plugin_single_present = cx.windows().contains(&plugin_single_handle);

            workbench.plugin_slots.clear_all_for_authority_switch(cx);
            plugin_authority_present = cx.windows().contains(&plugin_authority_handle);
        });
    });
    assert!(plugin_single_present);
    assert!(plugin_authority_present);
    assert!(!cx.update(|cx| cx.windows().contains(&plugin_single_handle)));
    assert!(!cx.update(|cx| cx.windows().contains(&plugin_authority_handle)));
    assert!(cx.read(|cx| workbench.read(cx).plugin_slots.floating_windows.is_empty()));
    assert_eq!(closed_with_free_workbench.get(), watched_ids.len());
}

#[test]
fn sidebar_width_clamps_to_tauri_limits_and_available_viewport_ratio() {
    assert_eq!(clamp_sidebar_panel_width(100.0, 1_600), 256.0);
    assert_eq!(clamp_sidebar_panel_width(900.0, 1_600), 480.0);
    assert_eq!(clamp_sidebar_panel_width(319.6, 1_600), 320.0);
    assert_eq!(clamp_sidebar_panel_width(900.0, 600), 270.0);
    assert_eq!(clamp_sidebar_panel_width(900.0, 360), 256.0);
}

#[test]
fn sidebar_animation_keeps_content_mounted_until_close_finishes() {
    let mut state = SidebarAnimationState::new(320.0, 0.0, true);

    assert!(state.needs_update(320.0, 0.0, false, true));
    let request = state.update_target(320.0, 0.0, false, true).unwrap();

    assert_eq!(state.from_value, 320.0);
    assert_eq!(state.target_value, 0.0);
    assert_eq!(state.from_opacity, 1.0);
    assert_eq!(state.target_opacity, 0.0);
    assert!(state.render_child);
    assert!(state.hide_scheduled);
    assert!(!state.finish_hide(request.wrapping_add(1)));
    assert!(state.finish_hide(request));
    assert!(!state.render_child);
    assert_eq!(state.from_value, 0.0);
    assert_eq!(state.target_value, 0.0);
    assert_eq!(state.from_opacity, 0.0);
    assert_eq!(state.target_opacity, 0.0);
    assert!(!state.is_travelling());
}

#[test]
fn floating_sidebar_hover_preview_does_not_replay_collapsed_inline_sidebar_width() {
    let mut state = SidebarAnimationState::new(320.0, 0.0, true);
    let hide_request = state
        .update_target(320.0, 0.0, false, true)
        .expect("collapsing inline sidebar should schedule hide");
    assert!(state.finish_hide(hide_request));

    // Opening hover preview sets `animate = false` on the collapsed inline
    // slot; closing hover preview flips `animate` back to `true`. Because
    // `finish_hide` settled the endpoints to 0, neither frame can restart a
    // 320 -> 0 width transition that bounces the main page.
    assert!(!state.needs_update(320.0, 0.0, false, false));
    assert!(!state.is_travelling());
    assert!(!state.needs_update(320.0, 0.0, false, true));
    assert!(!state.is_travelling());
    assert_eq!(state.from_value, 0.0);
    assert_eq!(state.target_value, 0.0);
}

#[test]
fn sidebar_animation_cancels_pending_hide_when_reopened() {
    let mut state = SidebarAnimationState::new(320.0, 0.0, true);
    let request = state.update_target(320.0, 0.0, false, true).unwrap();

    assert_eq!(state.update_target(320.0, 0.0, true, true), None);
    assert_eq!(state.from_value, 0.0);
    assert_eq!(state.target_value, 320.0);
    assert_eq!(state.from_opacity, 0.0);
    assert_eq!(state.target_opacity, 1.0);
    assert!(state.render_child);
    assert!(!state.hide_scheduled);
    assert!(!state.finish_hide(request));
}

#[test]
fn reduced_motion_updates_sidebar_visibility_immediately() {
    let mut state = SidebarAnimationState::new(320.0, 0.0, true);

    assert_eq!(state.update_target(320.0, 0.0, false, false), None);
    assert_eq!(state.target_value, 0.0);
    assert_eq!(state.target_opacity, 0.0);
    assert!(!state.render_child);
    assert!(!state.hide_scheduled);

    assert_eq!(state.update_target(320.0, 0.0, true, false), None);
    assert_eq!(state.target_value, 320.0);
    assert_eq!(state.target_opacity, 1.0);
    assert!(state.render_child);
}

#[test]
fn floating_sidebar_slides_in_and_keeps_its_mode_while_closing() {
    let mut state = SidebarFloatingAnimationState::new(320.0, None);
    let hover_preview = Some(SidebarFloatingPresentation::HoverPreview);

    assert!(state.needs_update(320.0, hover_preview, true));
    assert_eq!(state.update_target(320.0, hover_preview, true), None,);
    assert_eq!(state.animation.from_value, -320.0);
    assert_eq!(state.animation.target_value, 0.0);
    assert_eq!(state.animation.from_opacity, 0.0);
    assert_eq!(state.animation.target_opacity, 1.0);
    assert!(state.animation.render_child);

    assert_eq!(
        state.update_target(320.0, Some(SidebarFloatingPresentation::Drawer), true),
        None,
    );
    let request = state.update_target(320.0, None, true).unwrap();
    assert_eq!(state.animation.from_value, 0.0);
    assert_eq!(state.animation.target_value, -320.0);
    assert_eq!(state.presentation, SidebarFloatingPresentation::Drawer);
    assert!(state.animation.render_child);
    assert!(state.finish_hide(request));
    assert!(!state.animation.render_child);
}

#[test]
fn workbench_auto_collapse_preserves_the_docked_right_rail() {
    assert_eq!(
        calculate_workbench_auto_collapse(1_700, true, true, true, 320.0, 336.0),
        WorkbenchAutoCollapseState { sidebar: false }
    );
    assert_eq!(
        calculate_workbench_auto_collapse(1_600, true, true, true, 320.0, 336.0),
        WorkbenchAutoCollapseState { sidebar: false }
    );
    assert_eq!(
        calculate_workbench_auto_collapse(1_440, true, true, true, 320.0, 720.0),
        WorkbenchAutoCollapseState { sidebar: true }
    );
    assert_eq!(
        calculate_workbench_auto_collapse(1_200, true, true, false, 320.0, 336.0),
        WorkbenchAutoCollapseState { sidebar: false }
    );
}

#[test]
fn workbench_center_width_thresholds_are_halved() {
    assert_eq!(WORKBENCH_MIN_CENTER_WIDTH, 320.0);
    assert_eq!(WORKBENCH_PREVIEW_MIN_CENTER_WIDTH, 240.0);
    assert_eq!(
        calculate_workbench_auto_collapse(975, true, true, false, 320.0, 336.0),
        WorkbenchAutoCollapseState { sidebar: true }
    );
    assert_eq!(
        calculate_workbench_auto_collapse(976, true, true, false, 320.0, 336.0),
        WorkbenchAutoCollapseState { sidebar: false }
    );
}

#[test]
fn the_preview_seam_moves_the_width_every_docked_shell_draws() {
    let medium = vibex_ui::ShellLayout::resolve(954, 875);
    assert_eq!(medium.kind, ShellKind::Medium);
    assert_eq!(medium.preview_min_width, 300.0);
    let (minimum, maximum) = preview_panel_width_limits(
        954.0,
        medium.preview_min_width,
        0.0,
        RIGHT_ACTIVITY_BAR_WIDTH,
    );
    // The seam's floor is the width the panel is actually drawn at, so the
    // handle cannot advertise a bound the shell then ignores.
    assert_eq!(minimum, medium.preview_min_width);
    // 954 - right activity bar (40) - session page minimum (240).
    assert_eq!(maximum, 674.0);
    assert_eq!(
        resolved_preview_panel_width(
            520.0,
            954.0,
            medium.preview_min_width,
            0.0,
            RIGHT_ACTIVITY_BAR_WIDTH,
        ),
        520.0
    );
    // A stored width wider than the window allows lands on the ceiling
    // instead of on the pinned minimum the Medium shell used to impose.
    assert_eq!(
        resolved_preview_panel_width(
            2_000.0,
            954.0,
            medium.preview_min_width,
            0.0,
            RIGHT_ACTIVITY_BAR_WIDTH,
        ),
        maximum
    );
}

#[test]
fn a_preview_drag_stops_before_the_session_page_loses_its_minimum() {
    let wide = vibex_ui::ShellLayout::resolve(1_440, 900);
    assert_eq!(wide.kind, ShellKind::Wide);
    let (_, maximum) = preview_panel_width_limits(1_440.0, wide.preview_min_width, 260.0, 320.0);
    // Sidebar (260) + session page (240) + right rail (320) leave the panel
    // its ceiling.
    assert_eq!(maximum, 620.0);
    assert_eq!(
        1_440.0 - 260.0 - 320.0 - maximum,
        WORKBENCH_PREVIEW_MIN_CENTER_WIDTH
    );
}

#[test]
fn a_wide_preview_panel_keeps_the_width_the_old_ceiling_refused() {
    let (_, maximum) = preview_panel_width_limits(2_554.0, 360.0, 320.0, 336.0);
    // The only bound is the session page's minimum: a fixed panel cap or a
    // viewport share would stop the editor well short of this width.
    assert_eq!(maximum, 1_658.0);
    assert!(maximum > 900.0);
}

#[test]
fn preview_resize_drag_sweeps_across_session_column_into_fullscreen() {
    let (minimum, maximum) = preview_panel_width_limits(1_440.0, 460.0, 260.0, 40.0);
    let fullscreen = preview_panel_full_width(1_440.0, 460.0, 260.0, 40.0);
    assert_eq!(minimum, 360.0);
    assert_eq!(maximum, 900.0);
    assert_eq!(fullscreen, 1_140.0);

    // Normal resizing inside the docked range stays clamped to `[min, max]`.
    assert_eq!(
        resolve_preview_resize_drag(520.0, 880.0, 1_200.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::Docked(minimum)
    );
    assert_eq!(
        resolve_preview_resize_drag(520.0, 880.0, 500.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::Docked(900.0)
    );

    // Pulling left past `maximum` sweeps across the remaining session column
    // until the seam reaches the left edge threshold.
    assert_eq!(
        resolve_preview_resize_drag(520.0, 880.0, 380.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::Overdrag(1_020.0)
    );
    assert_eq!(
        resolve_preview_resize_drag(520.0, 880.0, 293.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::Overdrag(1_107.0)
    );
    assert_eq!(
        resolve_preview_resize_drag(520.0, 880.0, 292.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::EnterFullscreen
    );
    assert_eq!(
        resolve_preview_resize_drag(520.0, 880.0, 0.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::EnterFullscreen
    );

    // Starting when already at `maximum` (240 px session column) still sweeps
    // leftward into full screen and resizes cleanly back to the right.
    assert_eq!(
        resolve_preview_resize_drag(900.0, 500.0, 620.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::Docked(780.0)
    );
    assert_eq!(
        resolve_preview_resize_drag(900.0, 500.0, 380.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::Overdrag(1_020.0)
    );
    assert_eq!(
        resolve_preview_resize_drag(900.0, 500.0, 292.0, minimum, maximum, fullscreen),
        PreviewResizeDragUpdate::EnterFullscreen
    );

    // In a tight viewport with less than 2 * threshold remaining, dragging
    // right never triggers full screen, while dragging halfway across the
    // remaining strip does.
    assert_eq!(
        resolve_preview_resize_drag(400.0, 300.0, 310.0, 360.0, 400.0, 420.0),
        PreviewResizeDragUpdate::Docked(390.0)
    );
    assert_eq!(
        resolve_preview_resize_drag(400.0, 300.0, 295.0, 360.0, 400.0, 420.0),
        PreviewResizeDragUpdate::Overdrag(405.0)
    );
    assert_eq!(
        resolve_preview_resize_drag(400.0, 300.0, 290.0, 360.0, 400.0, 420.0),
        PreviewResizeDragUpdate::EnterFullscreen
    );
}

#[gpui::test]
fn dragging_preview_seam_to_left_edge_enters_fullscreen_and_exit_restores_session_page(
    cx: &mut TestAppContext,
) {
    struct PreviewFullscreenDragProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for PreviewFullscreenDragProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let window = cx.open_window(gpui::size(px(1_440.0), px(900.0)), |window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.workbench.sidebar_visible = true;
        ui_state.workbench.right_rail_visible = false;
        ui_state.workbench.preview_visible = true;
        ui_state.workbench.preview_width = 520.0;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        PreviewFullscreenDragProbe { workbench }
    });
    cx.run_until_parked();
    let probe = window.root(cx).expect("probe root");
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

    let (min_width, max_width, fullscreen_width) = window
        .update(cx, |_, window, cx| {
            let bounds = workbench.update(cx, |this, cx| {
                this.runtime_status = RuntimeStatus::Ready;
                this.startup_loading = false;
                this.onboarding.open = false;
                this.new_session_open = false;
                this.ui_state.workbench.preview_visible = true;
                this.last_visibility = WorkbenchVisibility::resolve(1_440, 900);
                let (min_w, max_w) = this
                    .right_panel_resize_limits(RightPanelKind::Preview, this.last_visibility, cx)
                    .expect("docked preview panel should expose resize limits");
                let full_w = this.preview_panel_fullscreen_width(this.last_visibility);
                (min_w, max_w, full_w)
            });
            let _ = window.draw(cx);
            bounds
        })
        .expect("initial workbench setup should succeed");
    assert!(fullscreen_width > max_width);

    // Dragging past `max_width` without reaching the left edge previews the
    // overdrag and settles back to `max_width` on release without entering
    // full screen.
    let _ = window.update(cx, |_, window, cx| {
        workbench.update(cx, |this, cx| {
            let start_width = this.preview_panel_width(this.last_visibility);
            let start_x = 900.0;
            this.right_panel_resize_drag = Some(RightPanelResizeDragState {
                panel: RightPanelKind::Preview,
                start_window_x: start_x,
                start_width,
                restore_width: this.ui_state.workbench.preview_width,
                min_width,
                max_width,
                fullscreen_width: Some(fullscreen_width),
                overdrag_width: None,
            });
            let mid_overdrag_x = start_x - (max_width + 64.0 - start_width);
            this.update_right_panel_resize(mid_overdrag_x, cx);
            assert!(!this.preview_fullscreen_active);
            assert_eq!(
                this.preview_panel_overdrag_width(this.last_visibility),
                Some((max_width + 64.0).round())
            );
            assert_eq!(this.ui_state.workbench.preview_width, max_width);
            this.finish_right_panel_resize(cx);
            assert!(this.right_panel_resize_drag.is_none());
            assert_eq!(
                this.preview_panel_overdrag_width(this.last_visibility),
                None
            );
            assert!(!this.preview_fullscreen_active);
            assert_eq!(this.preview_panel_width(this.last_visibility), max_width);
        });
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    // Dragging all the way to the left edge triggers editor full screen and
    // restores the pre-drag docked width so exiting full screen reveals the
    // session main page cleanly.
    let _ = window.update(cx, |_, window, cx| {
        workbench.update(cx, |this, cx| {
            this.ui_state.workbench.preview_width = 520.0;
            let start_width = this.preview_panel_width(this.last_visibility);
            let start_x = 900.0;
            this.right_panel_resize_drag = Some(RightPanelResizeDragState {
                panel: RightPanelKind::Preview,
                start_window_x: start_x,
                start_width,
                restore_width: this.ui_state.workbench.preview_width,
                min_width,
                max_width,
                fullscreen_width: Some(fullscreen_width),
                overdrag_width: None,
            });
            let left_edge_x = start_x - (fullscreen_width - start_width);
            this.update_right_panel_resize(left_edge_x, cx);
            assert!(this.right_panel_resize_drag.is_none());
            assert_eq!(this.ui_state.workbench.preview_width, 520.0);
        });
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    let _ = window.update(cx, |_, window, cx| {
        let code_wb = workbench.update(cx, |this, cx| {
            assert!(
                this.preview_fullscreen_active,
                "dragging to the left edge should activate editor full screen"
            );
            assert!(
                this.code_workbench.read(cx).fullscreen_active(),
                "CodeWorkbench should enter full screen identically to the button"
            );
            assert!(
                this.right_panel_resize_limits(RightPanelKind::Preview, this.last_visibility, cx)
                    .is_none(),
                "full screen hides the preview resize seam"
            );
            this.code_workbench.clone()
        });
        let _ = window.draw(cx);

        // Clicking the exit full screen control toggles CodeWorkbench back out
        // of full screen and restores the session main page beside the editor.
        code_wb.update(cx, |wb, cx| wb.toggle_fullscreen(cx));
    });
    cx.run_until_parked();

    let _ = window.update(cx, |_, window, cx| {
        workbench.update(cx, |this, cx| {
            assert!(
                !this.preview_fullscreen_active,
                "exiting full screen should return the session main page"
            );
            assert!(!this.code_workbench.read(cx).fullscreen_active());
            assert_eq!(this.preview_panel_width(this.last_visibility), 520.0);
            assert!(
                this.right_panel_resize_limits(RightPanelKind::Preview, this.last_visibility, cx)
                    .is_some(),
                "exiting full screen restores the docked preview resize seam"
            );
        });
        let _ = window.draw(cx);
    });
}

#[test]
fn new_session_uses_only_available_agents_and_preserves_valid_runtime_preference() {
    let mut agents = vibex_core::builtin_agent_definitions()
        .iter()
        .map(|definition| AgentSnapshotEntry::from_definition(definition, None, None))
        .collect::<Vec<_>>();
    assert_eq!(default_new_session_agent_id(&agents, None), None);

    agents
        .iter_mut()
        .find(|agent| agent.id.as_str() == "codex")
        .unwrap()
        .installed = true;
    assert_eq!(
        default_new_session_agent_id(&agents, None)
            .unwrap()
            .as_str(),
        "codex"
    );

    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![
            new_session_runtime_option("claude", "Claude Code"),
            new_session_runtime_option("codex", "Codex"),
        ],
    };
    assert_eq!(
        new_session_runtime_selection_for_agent(&catalog, None, None),
        None
    );
    let default = default_new_session_runtime_selection(&catalog, None).unwrap();
    assert_eq!(default.agent_id.as_str(), "codex");

    let mut preferred = catalog.options[0].selection.clone();
    preferred.reasoning_effort = Some("high".into());
    let resolved = default_new_session_runtime_selection(&catalog, Some(&preferred)).unwrap();
    assert_eq!(resolved, preferred);
    let claude = AgentId::parse("claude").unwrap();
    assert_eq!(
        new_session_runtime_selection_for_agent(&catalog, Some(&claude), None)
            .unwrap()
            .agent_id,
        claude
    );
}

/// A managed Agent whose download is still running is a page choice but not
/// a creatable one.
///
/// The two questions used to be one, which is why a first run showed neither
/// of the two Agents it had just enabled: the authority refuses to list an
/// Agent that is not installed yet, and the page drew whatever the authority
/// listed. The page now keeps the row — wearing the working pulse — and asks
/// the narrower question only when a session is asked for.
#[test]
fn a_downloading_agent_is_offered_but_not_creatable() {
    let mut agents = vibex_core::builtin_agent_definitions()
        .iter()
        .filter(|definition| vibex_core::is_user_visible_agent(&definition.id))
        .take(2)
        .map(|definition| AgentSnapshotEntry::from_definition(definition, None, None))
        .collect::<Vec<_>>();
    assert_eq!(agents.len(), 2);
    let downloading_id = agents[0].id.clone();
    let ready_id = agents[1].id.clone();

    agents[1].installed = true;
    let mut installing = vibex_core::AgentManagedInstallState::not_installed();
    installing.status = AgentManagedInstallStatus::Installing;
    agents[0].managed_install = installing.clone();
    agents[0].installed = false;

    assert!(is_new_session_agent_choice(&agents[0]));
    assert!(is_new_session_agent_downloading(&agents[0]));
    assert!(is_new_session_agent_offered(&agents[0]));
    assert!(
        !is_new_session_agent_available(&agents[0]),
        "a running download is not a usable installation"
    );
    assert!(is_new_session_agent_available(&agents[1]));
    assert!(!is_new_session_agent_downloading(&agents[1]));

    let offered = ordered_new_session_agent_choices(&agents, &AgentOrdering::default());
    assert_eq!(offered.len(), 2, "both Agents stay on the page");
    assert!(offered.iter().any(|agent| agent.id == downloading_id));
    let row = ordered_runtime_agent_choices(&agents, &AgentOrdering::default());
    assert_eq!(
        row.len(),
        1,
        "the runtime row only switches to a ready Agent"
    );
    assert_eq!(row[0].id, ready_id);

    // The page opened on the waiting Agent keeps it across the catalogue
    // reloads the bootstrap's per-Agent provider events cause.
    assert_eq!(
        default_new_session_agent_id(&agents, Some(&downloading_id)),
        Some(downloading_id.clone())
    );

    // A first run has nothing installed yet. The waiting Agent is then the
    // page's choice, because it is the only one the page can offer and the
    // press on it is what explains the wait.
    agents[1].installed = false;
    assert_eq!(
        default_new_session_agent_id(&agents, None),
        Some(downloading_id.clone())
    );
    agents[1].installed = true;

    // An upgrade over a working installation is not a wait: the Agent can
    // create a session, so it keeps its brand mark and its create button.
    let mut upgrading = vibex_core::AgentManagedInstallState::not_installed();
    upgrading.status = AgentManagedInstallStatus::Upgrading;
    upgrading.installed_version = Some("1.0.0".into());
    agents[1].managed_install = upgrading;
    agents[1].installed = true;
    assert!(!is_new_session_agent_downloading(&agents[1]));

    // `installed` alone would not answer the first-run question: discovery
    // reports an Agent installed as soon as its own CLI is on the machine,
    // and that is the state where the page looked ready while the Adapter
    // was still arriving. The version on disk is what settles it.
    let mut cli_found = vibex_core::AgentManagedInstallState::not_installed();
    cli_found.status = AgentManagedInstallStatus::Installing;
    agents[0].installed = true;
    agents[0].managed_install = cli_found.clone();
    assert!(
        is_new_session_agent_downloading(&agents[0]),
        "a discovered CLI is not the Adapter Vibex runs"
    );
    cli_found.installed_version = Some("1.0.0".into());
    agents[0].managed_install = cli_found;
    assert!(!is_new_session_agent_downloading(&agents[0]));
    agents[0].installed = false;
    agents[0].managed_install = installing;

    // The authority's own list filter is "enabled and installed", which
    // would have dropped the waiting Agent before the page ever saw it, so
    // both reads ask for the disabled rows and this filter decides.
    let mut hidden = agents[0].clone();
    hidden.enabled = false;
    hidden.installed = false;
    let kept = new_session_agent_snapshots(vec![agents[0].clone(), agents[1].clone(), hidden]);
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().any(|agent| agent.id == downloading_id));
    assert!(kept.iter().all(|agent| agent.enabled));

    // So is a managed Agent that is enabled but has not started installing:
    // a spinner for a download that is not running would never stop.
    let mut idle = vibex_core::AgentManagedInstallState::not_installed();
    idle.status = AgentManagedInstallStatus::NotInstalled;
    agents[0].managed_install = idle;
    assert!(!is_new_session_agent_downloading(&agents[0]));
}

/// The downloading chip wears the session row's own working mark, and the
/// press answers instead of creating the session.
#[test]
fn a_downloading_agent_chip_pulses_and_holds_the_draft() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("the new-session panel should remain inspectable");
    assert!(panel.contains("let agent_choices = self.new_session_agent_choices();"));
    // Both catalogue reads have to ask for the rows the authority's
    // "enabled and installed" filter would drop, or no chip can pulse.
    for loader in [
        "    fn load_agent_configured_catalog(",
        "    fn load_agent_overview(",
    ] {
        let body = source
            .split_once(loader)
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{loader} should remain inspectable"));
        assert!(
            body.contains("include_disabled: true"),
            "{loader} must read the rows a download leaves unusable"
        );
        assert!(body.contains("new_session_agent_snapshots("));
    }
    assert!(panel.contains("let downloading = is_new_session_agent_downloading(&agent);"));
    assert!(
        panel.contains("ActivityIndicator::sidebar(format!("),
        "the waiting chip wears the mark the session rows walk"
    );
    assert!(panel.contains(".size(px(NEW_SESSION_AGENT_CHIP_MARK_SIZE))"));
    assert!(
        panel.contains(".color(cx.theme().success)"),
        "the green of a turn that keeps going on its own"
    );
    assert!(
        panel.contains("runtime_agent_icon(&brand_identity)"),
        "the brand mark is restored once the download lands"
    );

    let guard = source
        .split_once("    fn guard_new_session_agent_download(")
        .and_then(|(_, tail)| tail.split_once("\nfn runtime_status_banner_is_visible("))
        .map(|(body, _)| body)
        .expect("the download guard should remain inspectable");
    assert!(guard.contains("hint_notification(NotificationType::Warning, notice)"));
    assert!(guard.contains(".id::<NewSessionAgentDownloadingNotification>()"));
    assert!(guard.contains(".autohide(true)"));
    assert!(guard.contains("Anchor::TopCenter"));
    assert!(
        !guard.contains("clear_new_session_message_draft"),
        "a refused attempt must leave the draft in the prompt"
    );
    assert!(guard.contains("return false;") && guard.contains("true"));

    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let refused = submit
        .find("if self.guard_new_session_agent_download(window, cx) {")
        .expect("submission should ask whether the Agent is still downloading");
    let clear = submit
        .find("self.clear_new_session_message_draft(window, cx);")
        .expect("the submitted draft should still be consumed on success");
    assert!(
        refused < clear,
        "the wait is reported before the draft is consumed"
    );
}

#[test]
fn new_session_runtime_preferences_are_remembered_per_agent() {
    let codex = AgentId::parse("codex").unwrap();
    let claude = AgentId::parse("claude").unwrap();
    let mut codex_selection = new_session_runtime_option("codex", "Codex").selection;
    codex_selection.reasoning_effort = Some("high".into());
    let mut claude_selection = new_session_runtime_option("claude", "Claude Code").selection;
    claude_selection.mode_id = Some("plan".into());
    let remembered = BTreeMap::from([
        (codex.clone(), codex_selection.clone()),
        (claude.clone(), claude_selection.clone()),
    ]);

    assert_eq!(
        new_session_runtime_preference_for_agent(
            &codex,
            Some(&claude_selection),
            &remembered,
            None,
        ),
        Some(codex_selection)
    );
    let provisional_codex = new_session_runtime_option("codex", "Codex").selection;
    assert_eq!(
        new_session_runtime_preference_for_agent(
            &codex,
            Some(&provisional_codex),
            &remembered,
            None,
        )
        .and_then(|selection| selection.reasoning_effort),
        Some("high".into())
    );
    let mut view_local_codex = remembered.get(&codex).unwrap().clone();
    view_local_codex
        .config_values
        .insert("instructions".into(), "keep while open".into());
    assert_eq!(
        new_session_runtime_preference_for_agent(
            &codex,
            Some(&view_local_codex),
            &remembered,
            None,
        ),
        Some(view_local_codex)
    );
    assert_eq!(
        new_session_runtime_preference_for_agent(
            &claude,
            Some(&claude_selection),
            &remembered,
            None,
        ),
        Some(claude_selection)
    );
}

#[test]
fn stale_runtime_switch_completion_cannot_replace_a_newer_preference() {
    let codex = AgentId::parse("codex").unwrap();
    let claude = AgentId::parse("claude").unwrap();
    let mut fence = RuntimePreferenceWriteFence::default();

    let first_codex = fence.begin(&codex);
    let claude_epoch = fence.begin(&claude);
    assert!(fence.is_current(&codex, first_codex));
    assert!(fence.is_current(&claude, claude_epoch));

    let newer_codex = fence.begin(&codex);
    assert!(!fence.is_current(&codex, first_codex));
    assert!(fence.is_current(&codex, newer_codex));
    assert!(fence.is_current(&claude, claude_epoch));
}

#[test]
fn provisional_catalog_fallback_does_not_hide_an_enriched_preference() {
    let enriched_option = new_session_runtime_option("codex", "Codex");
    let agent_id = enriched_option.selection.agent_id.clone();
    let mut remembered_selection = enriched_option.selection.clone();
    remembered_selection.reasoning_effort = Some("high".into());
    let remembered = BTreeMap::from([(agent_id.clone(), remembered_selection.clone())]);
    let mut provisional_option = enriched_option.clone();
    provisional_option.reasoning_efforts.clear();
    let provisional_catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![provisional_option],
    };

    let provisional = new_session_runtime_selection_for_agent(
        &provisional_catalog,
        Some(&agent_id),
        Some(&remembered_selection),
    )
    .unwrap();
    // A catalogue that publishes no Effort values yet cannot disprove the
    // remembered one, so the draft keeps it instead of dropping to a bare
    // option the picker renders as "no depth chosen".
    assert_eq!(
        provisional.reasoning_effort.as_deref(),
        Some("high"),
        "a provisional catalogue must not erase a remembered Effort"
    );

    let preferred =
        new_session_runtime_preference_for_agent(&agent_id, Some(&provisional), &remembered, None)
            .unwrap();
    let enriched_catalog = SessionRuntimeOptionCatalog {
        revision: 2,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![enriched_option],
    };
    let restored = new_session_runtime_selection_for_agent(
        &enriched_catalog,
        Some(&agent_id),
        Some(&preferred),
    )
    .unwrap();

    assert_eq!(restored, remembered_selection);
    assert_eq!(remembered.get(&agent_id), Some(&remembered_selection));
}

#[test]
fn new_session_runtime_selection_prefers_agent_account_across_instances_ahead_of_providers() {
    let antigravity = AgentId::parse("antigravity").unwrap();
    let local_ctx = vibex_core::AgentAuthContextId::new();
    let dev_ctx = vibex_core::AgentAuthContextId::new();
    let magpie_profile = ProviderProfileId::parse("provider_magpie").unwrap();

    let magpie_option = SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(
            antigravity.clone(),
            magpie_profile,
            "models/anyrouter/gemini-4-neon",
        ),
        agent_label: "Google Antigravity".into(),
        auth_source_label: "Magpie".into(),
        model_label: "models/anyrouter/gemini-4-neon".into(),
        reasoning_efforts: Vec::new(),
        modes: Vec::new(),
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let dev_account_opus = SessionRuntimeOption {
        selection: SessionRuntimeSelection {
            model: RuntimeModelSelection::explicit("claude-opus-5.5"),
            ..SessionRuntimeSelection::agent_default(antigravity.clone(), dev_ctx.clone())
        },
        agent_label: "Google Antigravity".into(),
        auth_source_label: "Agent Account".into(),
        model_label: "Claude Opus 5.5".into(),
        reasoning_efforts: Vec::new(),
        modes: Vec::new(),
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let dev_account_neon = SessionRuntimeOption {
        selection: SessionRuntimeSelection {
            model: RuntimeModelSelection::explicit("gemini-4-neon"),
            ..SessionRuntimeSelection::agent_default(antigravity.clone(), dev_ctx.clone())
        },
        agent_label: "Google Antigravity".into(),
        auth_source_label: "Agent Account".into(),
        model_label: "Gemini Neon".into(),
        reasoning_efforts: vec![SessionConfigValue {
            value: "xhigh".into(),
            label: Some("XHigh".into()),
        }],
        modes: vec![SessionConfigValue {
            value: "default".into(),
            label: Some("Default".into()),
        }],
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    // ProviderProfile sorts before AgentAccount in RuntimeOptionCatalogService,
    // so Magpie sits at index 0.
    let dev_catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![
            magpie_option.clone(),
            dev_account_opus.clone(),
            dev_account_neon.clone(),
        ],
    };

    // 1. Cross-instance AgentAccount preference with a foreign auth_context_id
    //    must match dev's AgentAccount + same model and preserve valid tuning.
    let local_preferred = SessionRuntimeSelection {
        model: RuntimeModelSelection::explicit("gemini-4-neon"),
        reasoning_effort: Some("xhigh".into()),
        mode_id: Some("default".into()),
        ..SessionRuntimeSelection::agent_default(antigravity.clone(), local_ctx.clone())
    };
    let resolved = new_session_runtime_selection_for_agent(
        &dev_catalog,
        Some(&antigravity),
        Some(&local_preferred),
    )
    .expect("should resolve against dev catalog");
    assert_eq!(
        resolved.auth_source,
        RuntimeAuthSource::agent_account(dev_ctx.clone())
    );
    assert_eq!(resolved.model_id(), Some("gemini-4-neon"));
    assert_eq!(resolved.reasoning_effort.as_deref(), Some("xhigh"));
    assert_eq!(resolved.mode_id.as_deref(), Some("default"));

    // 2. Foreign AgentAccount preference whose model no longer exists still
    //    stays on dev's AgentAccount rather than jumping to Magpie.
    let removed_model_preferred = SessionRuntimeSelection {
        model: RuntimeModelSelection::explicit("deprecated-neon"),
        ..SessionRuntimeSelection::agent_default(antigravity.clone(), local_ctx)
    };
    let resolved_account = new_session_runtime_selection_for_agent(
        &dev_catalog,
        Some(&antigravity),
        Some(&removed_model_preferred),
    )
    .expect("should fall back to dev AgentAccount");
    assert_eq!(
        resolved_account.auth_source,
        RuntimeAuthSource::agent_account(dev_ctx.clone())
    );

    // 3. With no preference, authenticated AgentAccount outranks ProviderProfile.
    let default_resolved =
        new_session_runtime_selection_for_agent(&dev_catalog, Some(&antigravity), None)
            .expect("should pick default option");
    assert_eq!(
        default_resolved.auth_source,
        RuntimeAuthSource::agent_account(dev_ctx)
    );

    // 4. An explicit ProviderProfile preference on dev is still respected.
    let explicit_magpie = new_session_runtime_selection_for_agent(
        &dev_catalog,
        Some(&antigravity),
        Some(&magpie_option.selection),
    )
    .expect("should honor explicit provider selection");
    assert_eq!(explicit_magpie, magpie_option.selection);
}

#[test]
fn runtime_provider_model_search_matches_provider_and_model_names() {
    assert!(runtime_search_matches(
        "openai",
        ["OpenAI Provider", "Claude Sonnet"]
    ));
    assert!(runtime_search_matches(
        "sonnet",
        ["OpenAI Provider", "Claude Sonnet"]
    ));
    assert!(!runtime_search_matches(
        "gemini",
        ["OpenAI Provider", "Claude Sonnet"]
    ));
    assert!(runtime_search_matches(
        "",
        ["OpenAI Provider", "Claude Sonnet"]
    ));
}

/// The most-used model leads its group until a search term says otherwise.
///
/// Frequency is the only ordering signal this surface has now that stars
/// are scoped to a source: a list that re-sorted itself by recency on every
/// reopen is exactly what the counts exist to prevent.
#[test]
fn a_frequently_used_model_leads_its_group() {
    let first = new_session_runtime_option("codex", "Codex");
    let mut second = first.clone();
    second.selection.model = RuntimeModelSelection::explicit("codex_model_mini");
    second.model_label = "Codex mini".into();
    let agent_id = first.selection.agent_id.clone();
    let auth_source = RuntimeAuthSourceSummary {
        source: first.selection.auth_source.clone(),
        auth_source_revision: 1,
        agent_id: agent_id.clone(),
        label: "Codex profile".into(),
        kind: RuntimeAuthSourceKind::ProviderProfile,
        availability: RuntimeAuthSourceAvailability::Available,
        account_hint: None,
        model_catalog_status: vibex_core::AgentAuthModelCatalogStatus::Available,
        supported_actions: Vec::new(),
    };
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: vec![auth_source],
        options: vec![first.clone(), second.clone()],
    };

    let models = |usage: &BTreeMap<String, u64>| {
        runtime_provider_groups_for_query(
            &catalog,
            std::slice::from_ref(&agent_id),
            "",
            false,
            &[],
            None,
            &[],
            usage,
            &BTreeMap::new(),
        )
        .into_iter()
        .flat_map(|group| {
            group
                .choices
                .into_iter()
                .map(|choice| runtime_model_selection_key(&choice.selection.model))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
    };

    assert_eq!(
        models(&BTreeMap::new()),
        vec![
            "model:codex_model".to_string(),
            "model:codex_model_mini".to_string()
        ]
    );
    let usage = BTreeMap::from([
        (
            vibex_desktop_model::runtime_selection_usage_key(&second.selection),
            3,
        ),
        (
            vibex_desktop_model::runtime_selection_usage_key(&first.selection),
            1,
        ),
    ]);
    assert_eq!(
        models(&usage),
        vec![
            "model:codex_model_mini".to_string(),
            "model:codex_model".to_string()
        ],
        "the frequently used model must lead its group"
    );
}

/// An empty search says what was searched for and what to try instead.
///
/// Without the query echoed back, a filtered list that matched nothing is
/// indistinguishable from a Provider that was never added.
#[test]
fn an_empty_model_search_echoes_the_query_and_names_the_next_step() {
    let (title, hint) = runtime_menu_search_empty_copy("deepsek");
    // The query is echoed verbatim, so this holds in every locale: the copy
    // around it is translated, the term the user typed is not.
    assert!(title.contains("deepsek"), "{title}");
    assert!(!hint.trim().is_empty());
}

#[test]
fn runtime_provider_model_selection_wraps_at_each_boundary() {
    assert_eq!(wrap_runtime_provider_model_selection(0, -1, 3), 2);
    assert_eq!(wrap_runtime_provider_model_selection(2, 1, 3), 0);
    assert_eq!(wrap_runtime_provider_model_selection(1, -1, 3), 0);
    assert_eq!(wrap_runtime_provider_model_selection(0, 1, 0), 0);
}

#[test]
fn runtime_model_choices_restore_only_a_valid_preferred_selection() {
    let option = new_session_runtime_option("codex", "Codex");
    let agent_id = option.selection.agent_id.clone();
    let auth_source = option.selection.auth_source.clone();
    let mut preferred = option.selection.clone();
    preferred.reasoning_effort = Some("high".into());
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option.clone()],
    };

    let choices = runtime_model_choices(&catalog, &agent_id, &auth_source, Some(&preferred), &[]);
    assert_eq!(choices[0].selection, preferred);

    let mut stale = preferred.clone();
    stale.reasoning_effort = Some("removed".into());
    let choices = runtime_model_choices(&catalog, &agent_id, &auth_source, Some(&stale), &[]);
    assert_eq!(choices[0].selection, option.selection);
}

#[test]
fn runtime_model_choices_restore_configuration_for_each_agent_profile_model() {
    let first = new_session_runtime_option("codex", "Codex");
    let mut second = first.clone();
    second.selection.model = RuntimeModelSelection::explicit("codex_model_mini");
    second.model_label = "Codex mini".into();
    let agent_id = first.selection.agent_id.clone();
    let auth_source = first.selection.auth_source.clone();
    let mut first_preference = first.selection.clone();
    first_preference.reasoning_effort = Some("high".into());
    first_preference.mode_id = Some("default".into());
    let mut second_preference = second.selection.clone();
    second_preference.reasoning_effort = Some("high".into());
    second_preference.mode_id = Some("default".into());
    let catalog = SessionRuntimeOptionCatalog {
        revision: 2,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![first, second],
    };

    let choices = runtime_model_choices(
        &catalog,
        &agent_id,
        &auth_source,
        None,
        &[first_preference.clone(), second_preference.clone()],
    );

    assert_eq!(choices.len(), 2);
    assert!(
        choices
            .iter()
            .any(|choice| choice.selection == first_preference)
    );
    assert!(
        choices
            .iter()
            .any(|choice| choice.selection == second_preference)
    );
}

#[test]
fn runtime_trigger_label_includes_provider_and_model() {
    let option = new_session_runtime_option("codex", "Codex");

    assert_eq!(
        runtime_provider_model_label(Some(&option), &option.selection),
        "Codex profile/Codex model"
    );
    assert_eq!(
        runtime_provider_model_label(None, &option.selection),
        "provider_codex/codex_model"
    );
    // The bare model label still exists for the surfaces that show a model
    // without its supplier; the Composer's and the home page's chips use the
    // pair above.
    assert_eq!(
        runtime_model_label(Some(&option), &option.selection),
        "Codex model"
    );
    assert_eq!(runtime_model_label(None, &option.selection), "codex_model");
}

/// The notice that explains a normalized mode names the catalogue's label,
/// and still names something when the catalogue no longer describes it.
#[test]
fn runtime_mode_label_reads_the_catalogue_and_falls_back_to_the_id() {
    let mut option = new_session_runtime_option("claude", "Claude Code");
    option.modes = vec![
        SessionConfigValue {
            value: "auto".into(),
            label: Some("Auto".into()),
        },
        SessionConfigValue {
            value: "default".into(),
            label: Some("Manual".into()),
        },
    ];
    let selection = option.selection.clone();
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option],
    };

    assert_eq!(
        runtime_mode_label(Some(&catalog), &selection, "default"),
        "Manual"
    );
    assert_eq!(
        runtime_mode_label(Some(&catalog), &selection, "removed"),
        "removed"
    );
    assert_eq!(runtime_mode_label(None, &selection, "auto"), "auto");
}

#[test]
fn reasoning_effort_control_never_invents_a_default_choice() {
    let mut selection = new_session_runtime_option("codex", "Codex").selection;
    assert_eq!(runtime_reasoning_effort_value(Some(&selection)), "");
    assert_eq!(runtime_reasoning_effort_value(None), "");

    selection.reasoning_effort = Some("medium".into());
    assert_eq!(runtime_reasoning_effort_value(Some(&selection)), "medium");
}

#[test]
fn persisted_runtime_preferences_exclude_freeform_feature_values() {
    let mut option = new_session_runtime_option("codex", "Codex");
    option.features = vec![
        SessionRuntimeFeature {
            id: "web_search".into(),
            label: "Web search".into(),
            description: None,
            kind: SessionRuntimeFeatureKind::Toggle,
            current_value: None,
            default_value: None,
            values: Vec::new(),
        },
        SessionRuntimeFeature {
            id: "instructions".into(),
            label: "Instructions".into(),
            description: None,
            kind: SessionRuntimeFeatureKind::String,
            current_value: None,
            default_value: None,
            values: Vec::new(),
        },
    ];
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option.clone()],
    };
    let mut selection = option.selection;
    selection
        .config_values
        .insert("web_search".into(), "true".into());
    selection
        .config_values
        .insert("instructions".into(), "do not persist this".into());

    let persisted = persisted_runtime_selection(Some(&catalog), &selection);

    assert_eq!(
        persisted.config_values,
        BTreeMap::from([("web_search".into(), "true".into())])
    );
}

#[test]
fn runtime_selection_validation_rejects_stale_feature_ids_and_values() {
    let mut option = new_session_runtime_option("codex", "Codex");
    option.features = vec![SessionRuntimeFeature {
        id: "approval_mode".into(),
        label: "Approval mode".into(),
        description: None,
        kind: SessionRuntimeFeatureKind::Select,
        current_value: Some(SessionConfigValue {
            value: "ask".into(),
            label: Some("Ask".into()),
        }),
        default_value: None,
        values: vec![
            SessionConfigValue {
                value: "ask".into(),
                label: Some("Ask".into()),
            },
            SessionConfigValue {
                value: "auto".into(),
                label: Some("Automatic".into()),
            },
        ],
    }];
    option
        .selection
        .config_values
        .insert("approval_mode".into(), "ask".into());
    let catalog = SessionRuntimeOptionCatalog {
        revision: 4,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option],
    };
    let mut selection = catalog.options[0].selection.clone();
    assert!(catalog_has_runtime_selection(&catalog, &selection));

    selection
        .config_values
        .insert("approval_mode".into(), "invalid".into());
    assert!(!catalog_has_runtime_selection(&catalog, &selection));
    selection.config_values.clear();
    selection
        .config_values
        .insert("removed_feature".into(), "true".into());
    assert!(!catalog_has_runtime_selection(&catalog, &selection));
}

/// A catalogue that has not been probed yet publishes no Effort values, no
/// Mode and no features. A remembered selection keeps all three rather than
/// being replaced by the bare catalogue option — that replacement is what
/// created every new session without the depth the reader had just chosen.
#[test]
fn provisional_catalog_accepts_a_selection_it_cannot_disprove() {
    let mut option = new_session_runtime_option("deepseek-harness", "DeepSeek Harness");
    option.reasoning_efforts.clear();
    option.modes.clear();
    option.features.clear();
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option],
    };

    let mut selection = catalog.options[0].selection.clone();
    selection.reasoning_effort = Some("max".into());
    selection.mode_id = Some("danger-full-access".into());
    selection
        .config_values
        .insert("agent".into(), "standard".into());
    assert!(catalog_has_runtime_selection(&catalog, &selection));

    // The same value the provisional catalog could not judge is rejected
    // once a probe publishes a level set that does not contain it.
    let mut enriched = catalog.clone();
    enriched.options[0].reasoning_efforts = vec![SessionConfigValue {
        value: "off".into(),
        label: Some("Off".into()),
    }];
    assert!(!catalog_has_runtime_selection(&enriched, &selection));
}

#[test]
fn new_session_agent_order_completes_reorders_and_discards_stale_ids() {
    let mut order = vec![
        "claude".to_string(),
        "stale".to_string(),
        "claude".to_string(),
    ];
    complete_string_order(
        &mut order,
        ["codex", "claude", "gemini"]
            .into_iter()
            .map(str::to_string)
            .collect(),
    );
    assert_eq!(order, ["claude", "codex", "gemini"]);

    assert!(move_string_relative(&mut order, "gemini", "claude", false,));
    assert_eq!(order, ["gemini", "claude", "codex"]);
}

#[test]
fn sidebar_reorder_preview_supports_fast_motion_and_release() {
    let ids = ["a", "b", "c", "d"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let target = reorder_target_from_cursor_offset(
        &ids,
        "b",
        SIDEBAR_REORDER_ROW_HEIGHT / 2.0
            + 2.0 * (SIDEBAR_REORDER_ROW_HEIGHT + SIDEBAR_SESSION_REORDER_GAP),
        SIDEBAR_REORDER_ROW_HEIGHT,
        SIDEBAR_SESSION_REORDER_GAP,
    );
    assert_eq!(target, Some(("d".to_string(), true)));

    let preview = reordered_string_ids(&ids, "b", "d", true);
    assert_eq!(preview, ["a", "c", "d", "b"]);
    assert_eq!(
        reorder_target_from_preview(&ids, &preview, "b"),
        Some(("d".to_string(), true))
    );
    assert_eq!(sidebar_reorder_row_offset(&ids, &preview, "b"), Some(-2));
    assert_eq!(sidebar_reorder_row_offset(&ids, &preview, "c"), Some(1));

    let moving = ["b".to_string(), "d".to_string()];
    let preview = reordered_string_ids_many(&ids, &moving, "c", true);
    assert_eq!(preview, ["a", "c", "b", "d"]);
    assert_eq!(
        reorder_target_from_preview_many(&ids, &preview, &moving),
        Some(("c".to_string(), true))
    );
    let mut committed = ids.clone();
    assert!(move_strings_relative(&mut committed, &moving, "c", true));
    assert_eq!(committed, preview);
}

#[test]
fn sidebar_session_drag_resolves_projection_aliases_by_session_id() {
    let source = crate::app::app_source();
    let drag = source
        .split_once("    fn start_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    fn preview_sidebar_session_reorder("))
        .map(|(body, _)| body)
        .expect("session drag setup should remain inspectable");

    assert!(drag.contains("workspace.workspace.id.as_str() == drag.workspace_id"));
    assert!(drag.contains(".any(|session| session.id == drag.session_id)"));
}

#[test]
fn sidebar_session_drag_uses_canonical_project_scope() {
    let source = crate::app::app_source();
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session renderer should remain inspectable");
    assert!(session.contains("project_scope_id: &str"));
    assert!(session.contains("project_id: project_scope_id.clone()"));
    assert!(source.contains("fn sidebar_session_project_scopes(&self)"));
    assert!(source.contains("project_scopes.get(left_id) == project_scopes.get(right_id)"));
}

/// The line under a session's title counts the branch, not the row.
///
/// It used to paint both counts whatever they were, so an idle session read
/// "0 running · 1 waiting" — a second status of the row it hangs under — and
/// it named the count that asks the reader for something with a word of its
/// own. Only the counts that carry information are painted, the waiting one
/// leads and says who it waits on, and a branch with nothing to report
/// paints no line at all.
#[test]
fn hidden_branch_summary_paints_only_the_counts_a_branch_hides() {
    let zh_cn = locale::ResolvedLocale::ZhCn;
    let both = sidebar_hidden_branch_summary(zh_cn, 2, 1).expect("counts should paint a line");
    assert_eq!(both.line, "子会话：1 等待用户 · 2 运行中");
    assert!(both.asks_for_user);

    let running = sidebar_hidden_branch_summary(zh_cn, 2, 0).expect("running should paint");
    assert_eq!(running.line, "子会话：2 运行中");
    assert!(!running.asks_for_user);

    let waiting = sidebar_hidden_branch_summary(zh_cn, 0, 1).expect("waiting should paint");
    assert_eq!(waiting.line, "子会话：1 等待用户");

    assert!(sidebar_hidden_branch_summary(zh_cn, 0, 0).is_none());
    assert_eq!(
        sidebar_hidden_branch_summary(locale::ResolvedLocale::En, 2, 1).map(|summary| summary.line),
        Some("1 waiting for you · 2 running".to_string())
    );
    assert_eq!(
        sidebar_hidden_branch_summary(locale::ResolvedLocale::ZhTw, 0, 1)
            .map(|summary| summary.line),
        Some("子會話：1 等待使用者".to_string())
    );
}

/// A row keeps reporting a branch until the branch's own rows are drawn.
///
/// Selecting a row asks for its branch, because that page is what tells the
/// tree where the session itself sits. The line under the title used to
/// follow the request instead of the answer, so it left the moment the row
/// was clicked — while the session it counted was still hidden, and with no
/// row on screen to carry what it asked for. Both rows ask the same
/// question now, and neither writes a count of its own.
#[test]
fn session_rows_report_a_branch_until_its_rows_are_drawn() {
    let source = crate::app::app_source();

    let hidden = source
        .split_once("    fn delegated_branch_hides_descendants(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the ancestor path"))
        .map(|(body, _)| body)
        .expect("the hidden-branch rule should remain inspectable");
    assert!(hidden.contains("if self.delegated_branch_is_collapsed(session_id)"));
    assert!(hidden.contains(".delegated_children(session_id)"));
    assert!(hidden.contains("self.delegated_child_visible_in_branch("));

    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session renderer should remain inspectable");
    assert!(
        session
            .contains(".filter(|_| self.delegated_branch_hides_descendants(&session_id_string))")
    );
    assert!(session.contains("sidebar_hidden_branch_summary("));
    let title = session
        .find(".child(row_title),")
        .expect("the session row should paint its title");
    let line = session
        .find(".when_some(branch_summary, |column, summary| {")
        .expect("the session row should paint the branch's line");
    let disclosure = session
        .find(".children(disclosure),")
        .expect("the session row should keep the branch's disclosure");
    assert!(title < line && line < disclosure);

    let child = source
        .split_once("    fn render_delegated_session_row(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The ownership tree in the order the sidebar draws it.")
        })
        .map(|(body, _)| body)
        .expect("child session row should remain inspectable");
    assert!(child.contains("self.delegated_branch_hides_descendants(&session_id)"));
    assert!(child.contains("sidebar_hidden_branch_summary("));
    // The child row no longer reads the line off the disclosure's own flag:
    // that flag is about the page, and the page is not the rows.
    assert!(!child.contains("if collapsed &&"));
}

#[test]
fn sidebar_organization_drag_preview_requires_flat_siblings() {
    let mixed_items = vec![
        SidebarOrganizationItem::Folder("folder-a".into()),
        SidebarOrganizationItem::Project("project-a".into()),
        SidebarOrganizationItem::Folder("folder-b".into()),
        SidebarOrganizationItem::Project("project-b".into()),
    ];
    let preview = vec![
        SidebarOrganizationItem::Project("project-b".into()),
        SidebarOrganizationItem::Project("project-a".into()),
    ];

    assert_eq!(
        sidebar_organization_items_with_drag_preview(&mixed_items, &preview),
        mixed_items
    );
    let flat_items = vec![
        SidebarOrganizationItem::Project("project-a".into()),
        SidebarOrganizationItem::Project("project-b".into()),
    ];
    assert_eq!(
        sidebar_organization_items_with_drag_preview(&flat_items, &preview),
        preview
    );
}

#[test]
fn sidebar_project_and_session_drags_use_full_preview_and_reorder_animation() {
    let source = crate::app::app_source();
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session renderer should remain inspectable");

    assert!(source.contains("SidebarProjectDragState"));
    assert!(source.contains("SidebarSessionDragState"));
    assert!(source.contains("SIDEBAR_DRAG_PREVIEW_WIDTH"));
    assert!(project.contains(
        "active_project_drag.is_some() || root_folder_drag_active || project_was_collapsed"
    ));
    assert!(project.contains("preview_sidebar_project_reorder("));
    assert!(project.contains("finish_sidebar_project_drag("));
    assert!(project.contains("Transition::new(SIDEBAR_REORDER_TRANSITION_DURATION)"));
    assert!(session.contains("preview_sidebar_session_reorder("));
    assert!(session.contains("finish_sidebar_session_drag("));
    assert!(session.contains("Transition::new(SIDEBAR_REORDER_TRANSITION_DURATION)"));
    assert!(project.contains(".on_mouse_up_out("));
    assert!(session.contains(".on_mouse_up_out("));
    assert!(source.contains("sidebar_organization_items_with_drag_preview(&items"));
    assert!(source.contains("flat_preview_enabled"));
    assert!(source.contains(".on_drop(cx.listener(|this, drag: &SidebarProjectDrag"));
    assert!(source.contains(".on_drop(cx.listener(|this, drag: &SidebarSessionDrag"));
}

#[test]
fn sidebar_modifier_selection_drags_projects_and_sessions_as_blocks() {
    let source = crate::app::app_source();
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session renderer should remain inspectable");

    assert!(source.contains("sidebar_move_selected_items: BTreeSet<SidebarOrganizationItem>"));
    assert!(source.contains("fn update_sidebar_move_selection("));
    for renderer in [project, session] {
        assert!(renderer.contains("event: &ClickEvent"));
        assert!(renderer.contains("modifiers.shift"));
        assert!(renderer.contains("modifiers.control || modifiers.platform"));
        assert!(renderer.contains("update_sidebar_move_selection("));
    }
    assert!(project.contains("project_ids: drag_project_ids"));
    assert!(session.contains("session_ids: drag_session_ids"));
    assert!(source.contains("move_many_relative("));
    assert!(source.contains("move_many_into("));
    assert!(source.contains("sidebar_drag_count_badge("));
}

/// A multi-selection is a multi-selection: the drag has to carry every row
/// the user picked, whatever the sidebar's sibling order happens to know.
#[test]
fn sidebar_drag_carries_the_whole_selection() {
    let source = crate::app::app_source();
    let drag_items = source
        .split_once("    fn sidebar_drag_items(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_sidebar_move_selection("))
        .map(|(body, _)| body)
        .expect("drag payload builder should remain inspectable");

    // The sibling order is a placement walk; anything it does not list is
    // appended instead of dropped, or a group member whose placement sits in
    // a collapsed folder would shrink the drag to the row it started on.
    let union = drag_items
        .find("let selected = self.sidebar_move_selection_items();")
        .expect("the payload should start from the rows the sidebar paints");
    let order_filter = drag_items
        .find(".sidebar_move_selection_order(primary, groups, project_scopes)")
        .expect("the payload should follow the sidebar order");
    assert!(union < order_filter);
    assert!(drag_items.contains("items.push(item.clone());"));
    assert!(drag_items.contains("items.insert(0, primary.clone());"));

    // The drag itself has to start even when the sibling order does not know
    // the row it started on, or the drop that leaves a group never runs.
    let drag_start = source
        .split_once("    fn start_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_sidebar_session_drag("))
        .map(|(body, _)| body)
        .expect("session drag setup should remain inspectable");
    let missing_primary = drag_start
        .find("if !original_ids.iter().any(|id| id == drag.session_id.as_str()) {")
        .expect("the sibling order may be missing the dragged row");
    let guard = &drag_start[missing_primary..];
    let body_start = guard.find('{').expect("the guard should open a block") + 1;
    let body_end = guard[body_start..]
        .find('}')
        .expect("the guard should close its block")
        + body_start;
    assert!(
        guard[body_start..body_end].contains("original_ids.push(drag.session_id.as_str()"),
        "a missing primary must be appended, not dropped"
    );
}

/// The pinned band is an order the sidebar paints, not a boundary a move
/// cannot cross: a range that starts on a pinned row and ends below it used
/// to collapse to one row, which left a multi-selection moving one session.
#[test]
fn sidebar_move_selection_scope_ignores_the_pinned_band() {
    let source = crate::app::app_source();
    let scope = source
        .split_once("fn sidebar_items_share_move_scope(")
        .and_then(|(_, tail)| tail.split_once("\nfn sidebar_selection_state("))
        .map(|(body, _)| body)
        .expect("selection scope should remain inspectable");

    assert!(scope.contains("project_scopes.get(left_id) == project_scopes.get(right_id)"));
    assert!(scope.contains("left.project_id == right.project_id"));
    assert!(!scope.contains("pinned_ids"));
}

/// A multi-selection must not cost a projection per painted row.
///
/// Resolving a drag payload and the batch commands walks the placement tree
/// and the session list, and the sidebar asks for both on every row it
/// paints. With a large shift/ctrl selection that cost `rows × selection ×
/// projection` in one frame and took the frame rate to single digits, so one
/// resolution per project is shared by the rest of its rows instead.
#[test]
fn a_multi_selection_resolves_once_per_project() {
    let source = crate::app::app_source();
    let render = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_root_children("))
        .map(|(body, _)| body)
        .expect("the sidebar renderer should remain inspectable");
    assert!(render.contains("self.sidebar_selection_index = SidebarSelectionIndex::default();"));

    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    assert!(session.contains(".sidebar_drag_items(&session_item)"));
    assert!(session.contains("self.sidebar_batch_selection(&session_item)"));
    assert!(!session.contains("sidebar_move_selection_order("));
    assert!(!session.contains("sidebar_group_join_candidates_for_sessions("));

    let slice = source
        .split_once("    fn sidebar_selection_slice(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Resolves one project's slice"))
        .map(|(body, _)| body)
        .expect("the slice resolver should remain inspectable");
    assert!(slice.contains("self.sidebar_selection_index.slices.get(&scope)"));
    assert!(slice.contains(".insert(scope, slice.clone());"));

    // The map every scope test reads is built once, from one projection.
    let scopes = source
        .split_once("    fn sidebar_row_scopes(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_sidebar_move_selection("))
        .map(|(body, _)| body)
        .expect("the scope map should remain inspectable");
    assert!(scopes.contains("let mut project_scopes = BTreeMap::new();"));
    assert!(!scopes.contains("sidebar_project_projections_with_workspace_order("));
}

#[test]
fn sidebar_drop_keeps_the_last_valid_target_until_release() {
    let source = crate::app::app_source();
    let setter = source
        .split_once("    fn set_sidebar_organization_drop_target_for_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn set_sidebar_organization_root_drop_target_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("organization drop target setter should remain inspectable");
    let invalid_return = setter
        .find("if !valid {")
        .expect("invalid typed targets should be ignored");
    let clear_previous = setter
        .find("self.sidebar_organization_root_drop_target = None;")
        .expect("a valid concrete target should replace the root target");
    assert!(invalid_return < clear_previous);
    assert!(setter[invalid_return..clear_previous].contains("return;"));
    assert!(source.contains("let direct_target = self.sidebar_project_drop_target.take();"));
    assert!(source.contains("let direct_target = self.sidebar_session_drop_target.take();"));
    assert!(source.contains("reorder_target_from_preview_many("));
}

#[test]
fn sidebar_project_and_session_rows_use_explicit_logo_sizes() {
    let source = crate::app::app_source();
    let trigger = source
        .split_once("            let project_logo_trigger =")
        .and_then(|(_, tail)| {
            tail.split_once("            self.render_sidebar_project_appearance_popover(")
        })
        .map(|(body, _)| body)
        .expect("project logo trigger should remain inspectable");
    assert!(trigger.contains(".w(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))"));
    assert!(trigger.contains(".h(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))"));
    assert!(trigger.contains(".child(project_logo)"));
    assert!(source.contains("const SIDEBAR_PROJECT_LOGO_DISPLAY_SIZE: f32 = 16.0;"));
    assert!(source.contains("const SIDEBAR_PROJECT_ICON_SLOT_SIZE: f32 = 30.0;"));
    let logo_renderer = source
        .split_once("fn sidebar_project_logo(")
        .and_then(|(_, tail)| tail.split_once("\nfn sidebar_project_logo_path("))
        .map(|(body, _)| body)
        .expect("project logo renderer should remain inspectable");
    assert!(
        logo_renderer
            .contains("sidebar_project_logo_icon(appearance.logo)\n        .with_size(size)")
    );
    assert!(source.contains("const SIDEBAR_LOGO_DISPLAY_SIZE: f32 = 14.0;"));
    assert!(source.contains("px(SIDEBAR_PROJECT_LOGO_DISPLAY_SIZE),\n            cx,"));
    assert!(source.contains("px(SIDEBAR_LOGO_DISPLAY_SIZE),\n        Some(if active"));
    assert!(source.contains("const SIDEBAR_PROJECT_REORDER_GAP: f32 = 12.0;"));

    let project_row = source
        .split_once("        let project_row = div()")
        .and_then(|(_, tail)| tail.split_once("\n        let mut session_elements"))
        .map(|(body, _)| body)
        .expect("project row should remain inspectable");
    assert!(project_row.contains(".text_base()"));
    assert!(source.contains("const SIDEBAR_ROW_ICON_SLOT_OVERHANG: f32 = -8.0;"));
    assert!(project_row.contains(".ml(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))"));
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    assert!(
        folder.contains("let root_level_folder = folder_scope == SidebarOrganizationScope::Root;")
    );
    assert!(folder.contains(
        ".when(root_level_folder, |this| {\n                this.left(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))"
    ));
    assert!(folder.contains(
        ".gap(px(if root_level_folder {\n                        SIDEBAR_ICON_TITLE_GAP\n                    } else {\n                        0.0\n                    }))"
    ));
    assert!(!folder.contains(".pl(px(16.0))"));
    assert!(folder.contains(
        ".size(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))\n                            .flex_none()\n                            .items_center()\n                            .justify_center()"
    ));
    assert!(folder.contains(".size(px(SIDEBAR_LOGO_DISPLAY_SIZE))"));
    assert!(!folder.contains(".size(px(SIDEBAR_PROJECT_LOGO_DISPLAY_SIZE))"));
    assert!(folder.contains(".when(!renaming, |this| this.child(div().flex_1()))"));
    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("workspace renderer should remain inspectable");
    assert!(workspace.contains("let workspace_offset = SIDEBAR_ROW_ICON_SLOT_OVERHANG;"));
    assert!(workspace.contains(".left(px(workspace_offset))"));
}

#[test]
fn sidebar_keeps_project_boundaries_wider_than_project_contents() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_root_children("))
        .map(|(body, _)| body)
        .expect("agent sidebar renderer should remain inspectable");
    assert!(source.contains("const SIDEBAR_PROJECT_GROUP_GAP: f32 = 12.0;"));
    assert!(source.contains("const SIDEBAR_PROJECT_CONTENT_GAP: f32 = 4.0;"));
    assert!(source.contains("const SIDEBAR_SESSION_CONTENT_GAP: f32 = 2.0;"));
    assert!(sidebar.contains(".gap(px(SIDEBAR_PROJECT_GROUP_GAP))"));

    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    assert!(project.contains(".gap(px(SIDEBAR_PROJECT_CONTENT_GAP))"));
    assert!(project.contains(".gap(px(SIDEBAR_SESSION_CONTENT_GAP))"));

    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("workspace renderer should remain inspectable");
    assert!(workspace.contains(".gap(px(SIDEBAR_SESSION_CONTENT_GAP))"));

    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    assert!(
        folder.contains(
            ".gap(px(SIDEBAR_SESSION_CONTENT_GAP))\n                        .pl(px(SIDEBAR_FOLDER_CHILD_INDENT))"
        )
    );
}

#[test]
fn session_view_aligns_session_logos_with_worktree_view() {
    let source = crate::app::app_source();
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");

    assert!(source.contains("const SIDEBAR_SESSION_VIEW_INDENT: f32 = 12.0;"));
    assert!(project.contains("this.pl(px(SIDEBAR_SESSION_VIEW_INDENT))"));
    assert!(!project.contains("this.pl_6()"));
}

#[test]
fn sidebar_project_logo_import_is_square_and_content_addressed() {
    let home = tempfile::tempdir().unwrap();
    let source = home.path().join("source.png");
    image::RgbaImage::from_fn(32, 16, |x, y| image::Rgba([x as u8, y as u8, 128, 255]))
        .save(&source)
        .unwrap();

    let file_name = import_sidebar_project_logo(&source, home.path()).unwrap();
    let installed = sidebar_project_logo_path(home.path(), &file_name).unwrap();
    assert_eq!(file_name.len(), 68);
    assert_eq!(image::image_dimensions(&installed).unwrap(), (256, 256));
    assert_eq!(
        import_sidebar_project_logo(&source, home.path()).unwrap(),
        file_name
    );
    assert!(sidebar_project_logo_path(home.path(), "../outside.png").is_none());
}

#[test]
fn sidebar_project_logo_import_rasterizes_svg_to_managed_png() {
    let home = tempfile::tempdir().unwrap();
    let source = home.path().join("source.svg");
    std::fs::write(
        &source,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16" viewBox="0 0 32 16"><rect width="32" height="16" fill="#1273de"/></svg>"##,
    )
    .unwrap();

    let file_name = import_sidebar_project_logo(&source, home.path()).unwrap();
    let installed = sidebar_project_logo_path(home.path(), &file_name).unwrap();
    assert!(file_name.ends_with(".png"));
    assert_eq!(image::image_dimensions(&installed).unwrap(), (256, 256));
    assert_eq!(
        image::open(installed)
            .unwrap()
            .to_rgba8()
            .get_pixel(128, 128),
        &image::Rgba([0x12, 0x73, 0xde, 0xff])
    );
}

#[test]
fn sidebar_project_logo_import_rejects_invalid_or_oversized_svg() {
    let home = tempfile::tempdir().unwrap();
    let invalid = home.path().join("invalid.svg");
    std::fs::write(&invalid, b"not an svg").unwrap();
    assert!(import_sidebar_project_logo(&invalid, home.path()).is_err());

    let oversized = home.path().join("oversized.svg");
    std::fs::write(
        &oversized,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="10000"/>"#,
    )
    .unwrap();
    assert_eq!(
        import_sidebar_project_logo(&oversized, home.path()).unwrap_err(),
        "the selected image dimensions are too large"
    );
}

#[test]
fn sidebar_drag_targets_are_owned_by_concrete_hitboxes() {
    let source = crate::app::app_source();
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    let project_row = project
        .split_once("        let project_row = div()")
        .and_then(|(_, tail)| tail.split_once("\n        let mut session_elements"))
        .map(|(body, _)| body)
        .expect("project row should remain inspectable");
    let project_container = project
        .split_once("        let project = v_flex()")
        .map(|(_, body)| body)
        .expect("project container should remain inspectable");
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session renderer should remain inspectable");

    // Each row owns one handler per drag type it accepts: a project row
    // takes projects, folders, sessions and groups; a folder row takes the
    // same four, because a group files like a session does.
    assert_eq!(project_row.matches(".on_drag_move(").count(), 4);
    assert!(!project_container.contains(".on_drag_move("));
    assert_eq!(
        folder
            .matches("if !event.bounds.contains(&event.event.position)")
            .count(),
        4
    );
    assert!(session.contains("if !inside_target"));
    assert!(session.contains("if !event.bounds.contains(&event.event.position)"));
    assert!(source.contains(".id(\"sidebar-root-drop-target\")"));
}

#[test]
fn sidebar_organization_folders_cover_scoped_creation_and_tree_dragging() {
    let source = crate::app::app_source();
    let creation = source
        .split_once("    fn create_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn delete_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("folder creation should remain inspectable");
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");

    assert!(source.contains("fn build_sidebar_root_menu("));
    assert!(source.contains("fn build_sidebar_folder_menu("));
    assert!(source.contains("this.create_sidebar_folder("));
    assert!(source.contains("this.begin_sidebar_folder_rename("));
    assert!(source.contains("this.delete_sidebar_folder("));
    assert!(source.contains("SidebarOrganizationScope::Project("));
    assert!(source.contains("move_many_to_scope_root_end("));
    assert!(source.contains("reveal_sidebar_organization_ancestors("));
    assert!(folder.contains("SidebarFolderDrag"));
    assert!(folder.contains("SidebarProjectDrag"));
    assert!(folder.contains("SidebarSessionDrag"));
    assert!(folder.contains("SidebarOrganizationDropPosition::Into"));
    assert!(folder.contains(".aria_expanded(!collapsed)"));
    assert!(folder.contains("SIDEBAR_FOLDER_CHILD_INDENT"));
    assert!(source.contains("sidebar_icon(\"icons/vibex/boxes.svg\")"));
    assert!(source.contains("finish_sidebar_rename_on_blur"));
    assert!(creation.contains("self.sidebar_state.collapsed_ids.remove(&project_id)"));
    assert!(creation.contains("self.queue_agent_ui_state()"));
}

#[test]
fn sidebar_folder_rows_start_a_session_that_lands_in_the_folder() {
    let source = crate::app::app_source();
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    assert!(folder.contains("let folder_starts_sessions = rt"));
    assert!(folder.contains("is_some_and(|folder| folder.project_id.is_some())"));
    assert!(folder.contains(".when(folder_starts_sessions, |this| {"));
    // The actions are a row: a column would stack the glyphs the moment a
    // second one joins the folder menu.
    assert!(folder.contains(
        "h_flex()\n                                        .id(rt.scoped_raw_id(format!(\n                                            \"sidebar-folder-actions-{folder_id}\"\n                                        )))"
    ));
    assert!(folder.contains("sidebar-folder-new-{folder_id}"));
    assert!(folder.contains("AnimatedIconKind::Plus"));
    assert!(folder.contains("this.open_new_session_in_folder("));
    assert!(folder.contains("sidebar_new_session_for_folder_label("));
    // The glyph is the whole control, so it carries the tooltip text as its
    // accessible name too.
    assert!(folder.contains(".accessibility_label(new_session_label.clone())"));
    assert!(folder.contains(".tooltip(new_session_label)"));
    assert!(source.contains("fn sidebar_new_session_for_folder_label("));

    let opening = source
        .split_once("    fn open_new_session_in_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn new_session_target_for_folder("))
        .map(|(body, _)| body)
        .expect("folder-started drafts should remain inspectable");
    assert!(
        opening
            .contains("let Some(target) = self.new_session_target_for_folder(&folder_id) else {")
    );
    assert!(opening.contains("self.open_new_session(Some(target), window, cx);"));
    // The folder row answers through the same setter the page's control
    // uses, so the folder the row picked and the folder the control shows
    // are one answer rather than two writes that could drift apart.
    assert!(opening.contains("self.set_new_session_folder(Some(folder_id.clone()), cx);"));
    assert!(!opening.contains("self.new_session_folder_id = Some(folder_id.clone());"));
    assert!(opening.contains("self.reveal_sidebar_folder(&folder_id);"));

    let resolution = source
        .split_once("    fn new_session_target_for_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn reveal_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("folder targeting should remain inspectable");
    assert!(resolution.contains("let project_id = folder.project_id.as_deref()?;"));
    assert!(resolution.contains("project.id.as_str() == project_id"));
    assert!(resolution.contains(".map(NewSessionOpenTarget::Workspace)"));
    assert!(resolution.contains(".map(NewSessionOpenTarget::Project)"));

    // The session has to be filed before the sidebar reconciles, or the row
    // spends a frame at the project root before moving into the folder.
    let registration = source
        .split_once("    fn open_pending_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_pending_new_session_workspace("))
        .map(|(body, _)| body)
        .expect("pending new-session registration should remain inspectable");
    let upsert = registration
        .find("self.upsert_session_snapshot(session);")
        .expect("the optimistic row should be published first");
    let file = registration
        .find("self.file_new_session_in_folder(&session_id);")
        .expect("a folder-owned draft should file its session");
    let reconcile = registration
        .find("self.reconcile_sidebar_state();")
        .expect("the sidebar should reconcile after the row exists");
    assert!(upsert < file && file < reconcile);

    let filing = source
        .split_once("    fn file_new_session_in_folder(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Files a session created from a group row's new-chat action")
        })
        .map(|(body, _)| body)
        .expect("folder filing should remain inspectable");
    assert!(filing.contains("organization.place_into_folder("));
    assert!(filing.contains("SidebarOrganizationItem::Session(session_id.as_str().to_string())"));
    assert!(filing.contains("is_none_or(|workspace_id| workspace_id == session_workspace_id)"));
    assert!(filing.contains("collapsed_folder_ids"));
    assert!(source.contains("self.new_session_folder_id = None;\n        self.new_session_group_id = None;\n        self.new_session_workspace.reset_after_success();"));
}

/// A folder's batch checkbox speaks for everything the folder shows: the
/// sessions filed at any depth, the members of the groups it holds, and —
/// for a root folder — every session of the projects inside it. A session
/// filed outside the folder stays out, so the checkbox never reaches past
/// the rows the reader can see under it.
#[test]
fn folder_batch_checkbox_governs_every_session_the_folder_shows() {
    fn session(session_id: &str, project_id: &str) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(session_id).expect("session id"),
            title: session_id.into(),
            project_id: ProjectId::parse(project_id).expect("project id"),
            workspace_id: WorkspaceId::new(),
            workspace_root: "/tmp/vibex-folder-batch".into(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms: 2,
            last_message_at_ms: 2,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        }
    }

    let sessions = vec![
        session("session_a", "project_a"),
        session("session_b", "project_a"),
        session("session_c", "project_a"),
        session("session_d", "project_a"),
        session("session_e", "project_b"),
    ];
    let session_projects = sessions
        .iter()
        .map(|session| {
            (
                session.id.as_str().to_string(),
                session.project_id.as_str().to_string(),
            )
        })
        .collect::<BTreeMap<_, _>>();

    let mut organization = SidebarOrganizationState::default();
    assert!(organization.create_folder("outer", "Outer", Some("project_a".into()), None));
    assert!(organization.create_folder(
        "inner",
        "Inner",
        Some("project_a".into()),
        Some("outer".into())
    ));
    assert!(organization.create_folder("root", "Root", None, None));
    assert!(organization.place_into_folder(
        &SidebarOrganizationItem::Session("session_a".into()),
        "outer",
        &session_projects
    ));
    assert!(organization.place_into_folder(
        &SidebarOrganizationItem::Session("session_b".into()),
        "inner",
        &session_projects
    ));
    // A group answers for its members: session_c renders under the group
    // row, which sits in the inner folder, wherever its own placement went.
    assert!(organization.create_group(
        "group-a",
        "Group A",
        "project_a",
        "workspace-a",
        &["session_c".to_string()],
        &BTreeMap::from([("session_c".to_string(), "workspace-a".to_string())]),
        Some("inner".into()),
    ));
    // session_d stays at the project root, which no folder holds.
    assert!(organization.place_into_folder(
        &SidebarOrganizationItem::Project("project_b".into()),
        "root",
        &session_projects
    ));

    let batches = sidebar_folder_batch_ids(&organization, &sessions);
    let governed = |folder_id: &str| batches.get(folder_id).cloned().unwrap_or_default();
    assert_eq!(governed("outer"), ["session_a", "session_b", "session_c"]);
    assert_eq!(governed("inner"), ["session_b", "session_c"]);
    assert_eq!(governed("root"), ["session_e"]);
    assert_eq!(batches.len(), 3);
}

/// A folder row carries the checkbox a project row does, in the same
/// column, and one click checks or clears every session the folder governs
/// without collapsing the row it sits on.
#[test]
fn folder_rows_carry_the_batch_checkbox_that_governs_their_sessions() {
    let source = crate::app::app_source();
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");

    // The containers share one toggle, and the folder resolves the sessions
    // it governs once per pass instead of walking the tree per row.
    assert!(source.contains("fn sidebar_folder_batch_ids("));
    assert!(!source.contains(concat!("fn toggle_project_", "batch_sessions(")));
    assert!(source.contains("fn toggle_batch_sessions("));
    assert!(source.contains(
        "self.sidebar_folder_batch_ids = if self.sidebar_batch_mode {\n            sidebar_folder_batch_ids(&self.ui_state.sidebar.organization, &self.sessions)"
    ));

    assert!(folder.contains("sidebar_selection_state(&folder_batch_ids"));
    assert!(folder.contains(".when(batch_mode, |this| this.pl(px(28.0)).pr_2())"));
    assert!(
        folder.contains(".id(rt.scoped_raw_id(format!(\"sidebar-folder-select-{folder_id}\")))")
    );
    assert!(folder.contains(
        ".absolute()\n                        .left_2()\n                        .top(px(9.0))"
    ));
    assert!(folder.contains("sidebar_selection_indicator(folder_batch_state, cx)"));
    assert!(folder.contains("this.toggle_batch_sessions_for_runtime("));
    assert!(folder.contains("folder_batch_ids.clone(),"));
    // The row's own click expands the folder, so the checkbox has to stop
    // the click at the control.
    assert!(folder.contains("cx.stop_propagation();"));
    // A folder with nothing under it paints a disabled box rather than one
    // that would select nothing.
    assert!(folder.contains("this.opacity(0.35).cursor_not_allowed()"));
}

#[test]
fn populated_sidebar_folders_require_delete_confirmation() {
    let source = crate::app::app_source();
    let confirmation = source
        .split_once("    fn confirm_delete_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("folder delete confirmation should remain inspectable");
    assert!(confirmation.contains("folder_contains_items(&folder_id)"));
    assert!(confirmation.contains("window.open_dialog"));
    assert!(confirmation.contains("DialogAction::new()"));
    assert!(confirmation.contains("this.delete_sidebar_folder(&folder_id, cx)"));

    let menu = source
        .split_once("    fn build_sidebar_folder_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_root_children("))
        .map(|(body, _)| body)
        .expect("folder menu should remain inspectable");
    assert!(menu.contains("this.confirm_delete_sidebar_folder("));
}

#[test]
fn scheduled_archive_folders_keep_their_menu_schedule_and_green_icon_contract() {
    let source = crate::app::app_source();
    let menu = source
        .split_once("    fn build_sidebar_folder_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_root_children("))
        .map(|(body, _)| body)
        .expect("folder menu should remain inspectable");
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");

    assert!(source.contains("SIDEBAR_AUTO_ARCHIVE_CHECK_INTERVAL"));
    assert!(source.contains("start_sidebar_auto_archive_schedule(cx)"));
    assert!(source.contains("apply_sidebar_scheduled_archives(unix_timestamp_ms())"));
    assert!(menu.contains("if has_project_scope"));
    assert!(menu.contains("Advanced properties"));
    assert!(menu.contains("Scheduled archive"));
    assert!(menu.contains("submenu = submenu.submenu_with_icon("));
    assert!(menu.contains("for days in 1..=SIDEBAR_AUTO_ARCHIVE_MAX_DAYS"));
    assert!(folder.contains("folder.auto_archive_after_days"));
    assert!(folder.contains("if auto_archive_after_days.is_some()"));
    assert!(folder.contains("cx.theme().success"));
}

/// A row waiting for a scheduled send owns its own posture: the clock while
/// it waits — including through the `Initializing` a session reports before
/// its first message — the time left as a countdown, and the message itself
/// as the name until the send leaves the queue.
#[test]
fn a_scheduled_row_keeps_its_clock_counts_down_and_borrows_its_name() {
    let source = crate::app::app_source();
    let row = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("the session row should remain inspectable");

    // The clock the row reports is the shared one every row reports, so a
    // delegated child row waits on the same gate.
    let posture = source
        .split_once("    fn scheduled_message_at_for_row(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The status column one session row paints.")
        })
        .map(|(body, _)| body)
        .expect("the scheduled posture should remain inspectable");
    assert!(posture.contains("AgentSessionState::Initializing"));
    assert!(posture.contains("AgentSessionState::Idle"));
    assert!(!posture.contains("AgentSessionState::Running"));

    assert!(
        row.contains("self.scheduled_message_at_for_row(Some(rt), &session.id, display_state)")
    );
    assert!(row.contains(".pending_scheduled_session_title(session)"));
    assert!(row.contains(".child(row_title)"));

    // The column paints the clock's mark where the generic state indicator
    // would go, or a waiting row would keep painting the spinner it
    // replaces. The countdown is the time label of the same column.
    let column = source
        .split_once("    fn render_sidebar_status_column(")
        .and_then(|(_, tail)| tail.split_once("\n    #[allow(clippy::too_many_arguments)]"))
        .map(|(body, _)| body)
        .expect("the status column should remain inspectable");
    assert!(column.contains("self.render_scheduled_session_indicator(id_key.as_str(), at_ms, cx)"));
    assert!(
        column.contains("message_schedule::format_schedule_countdown("),
        "a waiting row reads as the time left to wait"
    );
    let mark = column
        .find("Some(self.render_scheduled_session_indicator(id_key.as_str(), at_ms, cx))")
        .expect("the column should render the scheduled indicator");
    let spinner = column
        .find("sidebar_session_state_mark(")
        .expect("the column should render the session state mark");
    assert!(mark < spinner);
}

#[test]
fn sidebar_row_context_menus_do_not_fall_through_to_the_root_menu() {
    let source = crate::app::app_source();
    let group = source
        .split_once("    fn render_sidebar_group(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("group renderer should remain inspectable");
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    let workspace = source
        .split_once("    fn render_sidebar_workspace(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("workspace renderer should remain inspectable");
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session renderer should remain inspectable");

    for (label, row) in [
        ("group", group),
        ("folder", folder),
        ("project", project),
        ("workspace", workspace),
        ("session", session),
    ] {
        let stop_pos = row
            .find(".on_mouse_down(MouseButton::Right")
            .unwrap_or_else(|| {
                panic!("{label} row must stop right-click propagation to the root menu")
            });
        let menu_pos = row
            .find(".context_menu(")
            .unwrap_or_else(|| panic!("{label} row must mount a context menu"));
        assert!(
            stop_pos < menu_pos,
            "{label} row must mount .context_menu(...) on an inner child so the outer row's on_mouse_down(Right) stop_propagation does not swallow it before ContextMenu receives the click"
        );
        assert!(
            row[stop_pos..menu_pos].contains(".child("),
            "{label} row must place .context_menu(...) inside a child element rather than directly on the element that stops right-click propagation"
        );
    }
}

#[gpui::test]
fn sidebar_rows_open_their_own_context_menu_on_right_click(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.sidebar.hierarchy_mode = SidebarHierarchyMode::Detailed;
        ui_state
            .sidebar
            .organization
            .create_folder("folder_alpha", "Folder Alpha", None, None);
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        this.runtime_status = RuntimeStatus::Ready;
        this.startup_loading = false;
        this.onboarding.open = false;
        let project_id = ProjectId::parse("project_alpha").expect("valid project id");
        let workspace_id = WorkspaceId::parse("workspace_alpha").expect("valid workspace id");
        let project = ProjectRecord {
            id: project_id.clone(),
            name: "Project Alpha".into(),
            root_path: "/tmp/project_alpha".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        let workspace = WorkspaceRecord {
            id: workspace_id,
            project_id,
            root_path: "/tmp/project_alpha".into(),
            mode: WorkspaceMode::VibexWorktree,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        this.workspaces = vec![(project, workspace)];
        this.ui_state
            .sidebar
            .collapsed_project_ids
            .retain(|id| id != "project_alpha");
        this.invalidate_sidebar_projection_cache();
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let targeted_cases = [
        (
            "sidebar-folder-row-folder_alpha",
            SidebarContextMenuTarget::Folder("folder_alpha".to_string()),
        ),
        (
            "sidebar-project-row-project_alpha",
            SidebarContextMenuTarget::Project("project_alpha".to_string()),
        ),
    ];

    for (selector, expected_target) in targeted_cases {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} should be laid out in the sidebar"));
        let click_point = bounds.center();
        cx.simulate_mouse_down(click_point, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(click_point, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        workbench.read_with(cx, |this, _| {
            assert_eq!(
                this.sidebar_context_menu_target.as_ref(),
                Some(&expected_target),
                "right-clicking {selector} must open its own context menu"
            );
        });

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        workbench.read_with(cx, |this, _| {
            assert_eq!(
                this.sidebar_context_menu_target, None,
                "pressing escape must dismiss the context menu for {selector}"
            );
        });
    }

    let workspace_bounds = cx
        .debug_bounds("sidebar-workspace-row-workspace_alpha")
        .expect("sidebar-workspace-row-workspace_alpha should be laid out in the sidebar");
    let workspace_click = workspace_bounds.center();
    cx.simulate_mouse_down(workspace_click, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(workspace_click, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    workbench.read_with(cx, |this, _| {
        assert_eq!(
            this.sidebar_context_menu_target, None,
            "right-clicking a workspace row must not open a project or folder menu"
        );
    });
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    workbench.read_with(cx, |this, _| {
        assert!(
            this.ui_state
                .sidebar
                .organization
                .folders
                .values()
                .any(|folder| {
                    folder.project_id.as_deref() == Some("project_alpha")
                        && folder.workspace_id.as_deref() == Some("workspace_alpha")
                }),
            "activating the menu opened by right-clicking sidebar-workspace-row-workspace_alpha must run the workspace menu (not the root sidebar menu)"
        );
    });
}

#[test]
fn sidebar_organization_preserves_flat_session_order_contract() {
    let source = crate::app::app_source();
    let drag = source
        .split_once("    fn start_sidebar_session_drag(")
        .and_then(|(_, tail)| tail.split_once("\n    fn preview_sidebar_session_reorder("))
        .map(|(body, _)| body)
        .expect("session drag setup should remain inspectable");
    let drop = source
        .split_once("    fn apply_sidebar_organization_drop_for_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn sidebar_organization_drop_position_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("organization drop should remain inspectable");

    assert!(drag.contains(".flat_map(|group| &group.workspaces)"));
    assert!(drop.contains("ordered_sidebar_session_projects()"));
    assert!(drop.contains("if organization_changed || legacy_order_changed"));
}

#[test]
fn sidebar_session_changes_publish_remote_invalidations() {
    let source = crate::app::app_source();
    let order = source
        .split_once("    fn move_session_order_relative(")
        .and_then(|(_, tail)| tail.split_once("\n    fn move_new_session_agent_order_relative("))
        .map(|(body, _)| body)
        .expect("session reorder should remain inspectable");
    let drop = source
        .split_once("    fn apply_sidebar_organization_drop_for_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn sidebar_organization_drop_position_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("organization drop should remain inspectable");

    assert!(source.contains("fn publish_sidebar_invalidation(&self)"));
    assert!(order.contains("self.publish_sidebar_invalidation();"));
    assert!(drop.contains("self.publish_sidebar_invalidation();"));
    assert!(source.contains("this.publish_sidebar_invalidation();"));
}

#[test]
fn session_snapshot_invalidation_follows_sidebar_reconciliation() {
    let source = crate::app::app_source();
    let upsert = source
        .split_once("    fn upsert_session_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_turn_pending("))
        .map(|(body, _)| body)
        .expect("session snapshot helper should remain inspectable");
    assert!(!upsert.contains("publish_sidebar_invalidation"));

    let dispatch = source
        .split_once("    fn dispatch_composer_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn maybe_dispatch_next_composer_queue_message(")
        })
        .map(|(body, _)| body)
        .expect("composer dispatch should remain inspectable");
    let snapshot = dispatch
        .find("this.upsert_session_snapshot(session.clone());")
        .expect("completion should reconcile the authoritative snapshot");
    let reconcile = dispatch
        .find("this.reconcile_sidebar_state();")
        .expect("completion should reconcile sidebar state");
    let publish = dispatch
        .find("this.publish_sidebar_invalidation();")
        .expect("completion should notify remote sidebar clients");
    assert!(snapshot < reconcile && reconcile < publish);
}

#[test]
fn sidebar_organization_drop_preserves_target_folder_collapsed_state() {
    let source = crate::app::app_source();
    let drop = source
        .split_once("    fn apply_sidebar_organization_drop_for_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn sidebar_organization_drop_position_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("organization drop should remain inspectable");

    assert!(drop.contains("SidebarOrganizationDropPosition::Into"));
    assert!(!drop.contains("collapsed_folder_ids"));
}

#[test]
fn agent_brand_assets_match_tauri_identity_priority_and_theme_behavior() {
    assert_eq!(
        agent_brand_asset("OpenCode Gemini"),
        Some(AgentBrandAsset {
            path: "icons/vibex/opencode.svg",
            uses_current_color: false,
        }),
    );
    assert_eq!(
        agent_brand_asset("Google Gemini"),
        Some(AgentBrandAsset {
            path: "icons/vibex/gemini.svg",
            uses_current_color: false,
        }),
    );
    assert_eq!(
        agent_brand_asset("GitHub Copilot"),
        Some(AgentBrandAsset {
            path: "icons/vibex/copilot.svg",
            uses_current_color: true,
        }),
    );
    assert_eq!(
        agent_brand_asset("OpenAI Codex"),
        Some(AgentBrandAsset {
            path: "icons/vibex/openai.svg",
            uses_current_color: true,
        }),
    );
    assert_eq!(agent_brand_asset("custom acp"), None);

    let mut custom = AgentSnapshotEntry::from_definition(
        vibex_core::builtin_agent_definitions().first().unwrap(),
        None,
        None,
    );
    custom.id = AgentId::parse("custom-acp").unwrap();
    custom.label = "Custom Agent".into();
    custom.command = Some(vibex_core::AgentCommandConfig {
        command: "opencode".into(),
        args: Vec::new(),
    });
    custom.params = serde_json::json!({ "preset": "gemini" });
    assert_eq!(
        agent_brand_asset(&agent_brand_identity(&custom)),
        Some(AgentBrandAsset {
            path: "icons/vibex/opencode.svg",
            uses_current_color: false,
        }),
    );

    custom.command = None;
    assert_eq!(
        agent_brand_asset(&agent_brand_identity(&custom)),
        Some(AgentBrandAsset {
            path: "icons/vibex/gemini.svg",
            uses_current_color: false,
        }),
    );
}

#[test]
fn sidebar_session_logo_prefers_the_latest_desired_agent() {
    let persisted = AgentId::parse("codex").unwrap();
    let cached = AgentId::parse("claude").unwrap();
    let selected = AgentId::parse("opencode").unwrap();

    assert_eq!(
        sidebar_session_agent_id(&persisted, Some(&selected), Some(&cached)),
        selected
    );
    assert_eq!(
        sidebar_session_agent_id(&persisted, None, Some(&cached)),
        cached
    );
    assert_eq!(sidebar_session_agent_id(&persisted, None, None), persisted);
}

#[test]
fn sidebar_session_time_uses_local_calendar_days() {
    let at = |day, hour, minute| {
        chrono::NaiveDate::from_ymd_opt(2026, 8, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    };
    let now = at(18, 0, 1);

    assert_eq!(
        format_sidebar_session_time_at(
            at(17, 23, 59),
            now,
            locale::ResolvedLocale::ZhCn,
            locale::strings(locale::ResolvedLocale::ZhCn),
        ),
        "昨天"
    );
    assert_eq!(
        format_sidebar_session_time_at(
            at(18, 0, 0),
            now,
            locale::ResolvedLocale::En,
            locale::strings(locale::ResolvedLocale::En),
        ),
        "00:00"
    );
    assert_eq!(
        format_sidebar_session_time_at(
            at(16, 23, 59),
            now,
            locale::ResolvedLocale::En,
            locale::strings(locale::ResolvedLocale::En),
        ),
        "2 days ago"
    );
}

#[test]
fn sidebar_session_display_state_projects_each_locally_pending_turn() {
    assert_eq!(
        sidebar_session_display_state(AgentSessionState::Idle, true),
        AgentSessionState::Running
    );
    assert_eq!(
        sidebar_session_display_state(AgentSessionState::Idle, false),
        AgentSessionState::Idle
    );
    assert_eq!(
        sidebar_session_display_state(AgentSessionState::Error, false),
        AgentSessionState::Error
    );
    assert_eq!(
        sidebar_session_display_state(AgentSessionState::Running, false),
        AgentSessionState::Running
    );
    // An optimistic local turn must not cover a session that is already
    // parked on the user, or the row would spin while waiting for an
    // answer that only the user can give.
    assert_eq!(
        sidebar_session_display_state(AgentSessionState::NeedsInput, true),
        AgentSessionState::NeedsInput
    );
    // A failed session that is asked to work again stops reading as failed
    // as soon as the local dispatch exists: the failure belongs to the
    // previous turn, and the replacement turn can spend a while preparing
    // its runtime before the authority reports `Running`.
    assert_eq!(
        sidebar_session_display_state(AgentSessionState::Error, true),
        AgentSessionState::Running
    );
}

/// The toolbar filter names the postures the status column already draws,
/// so a row is never hidden for a reason the reader cannot see on it.
#[test]
fn the_sidebar_session_filter_matches_the_rows_status_column() {
    let mut session = AgentSession {
        id: VibexSessionId::parse("session_filter").expect("session id"),
        title: "Filter".into(),
        project_id: ProjectId::parse("project_filter").expect("project id"),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/tmp/vibex-filter".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Running,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 2,
        last_message_at_ms: 2,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };
    // Unread and pinned are facts about the reader's own view of the row,
    // not the Agent's state, so they come from the shell's sets. The session
    // starts settled so the two are checked with nothing else true about it.
    session.state = AgentSessionState::Idle;
    let unread = BTreeSet::<String>::new();
    let pinned = BTreeSet::<String>::new();
    let filters = |options: &[SidebarSessionFilter]| {
        let mut filters = SidebarSessionFilters::default();
        for filter in options {
            filters.toggle(*filter, true);
        }
        filters
    };
    let keeps = |state: AgentSessionState, filters: SidebarSessionFilters| {
        sidebar_session_matches_filter(
            &session,
            filters,
            state,
            &unread,
            &pinned,
            SidebarSessionControlKind::user_only(),
        )
    };

    // No checked posture is the "All sessions" state.
    assert!(keeps(
        AgentSessionState::Idle,
        SidebarSessionFilters::default()
    ));
    assert!(keeps(
        AgentSessionState::Running,
        filters(&[SidebarSessionFilter::Running])
    ));
    // A session still preparing its runtime has no row of its own yet; it
    // reads as running, exactly as the status column draws it.
    assert!(keeps(
        AgentSessionState::Initializing,
        filters(&[SidebarSessionFilter::Running])
    ));
    assert!(!keeps(
        AgentSessionState::NeedsInput,
        filters(&[SidebarSessionFilter::Running])
    ));
    assert!(keeps(
        AgentSessionState::NeedsInput,
        filters(&[SidebarSessionFilter::WaitingForYou])
    ));
    assert!(keeps(
        AgentSessionState::Error,
        filters(&[SidebarSessionFilter::Failed])
    ));
    assert!(!keeps(
        AgentSessionState::Running,
        filters(&[SidebarSessionFilter::Failed])
    ));
    assert!(!keeps(
        AgentSessionState::Idle,
        filters(&[SidebarSessionFilter::Unread])
    ));
    assert!(!keeps(
        AgentSessionState::Idle,
        filters(&[SidebarSessionFilter::Pinned])
    ));

    // Several checked postures are a union: a row that matches either one
    // stays, and only a row that matches neither is hidden.
    let running_or_failed = filters(&[SidebarSessionFilter::Running, SidebarSessionFilter::Failed]);
    assert!(keeps(AgentSessionState::Running, running_or_failed));
    assert!(keeps(AgentSessionState::Error, running_or_failed));
    assert!(!keeps(AgentSessionState::Idle, running_or_failed));
    assert!(!keeps(AgentSessionState::NeedsInput, running_or_failed));

    let unread = BTreeSet::from([session.id.as_str().to_string()]);
    let pinned = BTreeSet::from([session.id.as_str().to_string()]);
    assert!(sidebar_session_matches_filter(
        &session,
        filters(&[SidebarSessionFilter::Unread]),
        AgentSessionState::Idle,
        &unread,
        &pinned,
        SidebarSessionControlKind::user_only(),
    ));
    assert!(sidebar_session_matches_filter(
        &session,
        filters(&[SidebarSessionFilter::Pinned]),
        AgentSessionState::Idle,
        &unread,
        &pinned,
        SidebarSessionControlKind::user_only(),
    ));
    // The reader facts are independent toggles too.
    assert!(sidebar_session_matches_filter(
        &session,
        filters(&[SidebarSessionFilter::Unread, SidebarSessionFilter::Pinned,]),
        AgentSessionState::Idle,
        &unread,
        &pinned,
        SidebarSessionControlKind::user_only(),
    ));

    // A narrowed filter is what makes an empty column say "nothing matches"
    // instead of "there are no sessions", and it is what lights the funnel.
    assert!(!SidebarSessionFilters::default().narrowed());
    assert!(filters(&[SidebarSessionFilter::Unread]).narrowed());
    assert!(filters(&[SidebarSessionFilter::Running, SidebarSessionFilter::Pinned,]).narrowed());
}

/// Checking one posture must not clear the others, and checking "All
/// sessions" clears every posture under it.
#[test]
fn the_session_filter_toggles_independently_and_all_clears_the_rest() {
    let mut filters = SidebarSessionFilters::default();
    assert!(!filters.narrowed());
    filters.toggle(SidebarSessionFilter::Running, true);
    filters.toggle(SidebarSessionFilter::Unread, true);
    assert!(filters.contains(SidebarSessionFilter::Running));
    assert!(filters.contains(SidebarSessionFilter::Unread));
    assert!(!filters.contains(SidebarSessionFilter::Failed));

    // Unchecking one row leaves the other checked: the rows are
    // independent, unlike the old radio-style filter.
    filters.toggle(SidebarSessionFilter::Running, false);
    assert!(!filters.contains(SidebarSessionFilter::Running));
    assert!(filters.contains(SidebarSessionFilter::Unread));
    filters.toggle(SidebarSessionFilter::Unread, false);
    assert!(!filters.narrowed());
    assert_eq!(filters, SidebarSessionFilters::default());

    // The caption names every checked posture instead of one.
    let mut two = SidebarSessionFilters::default();
    two.toggle(SidebarSessionFilter::Running, true);
    two.toggle(SidebarSessionFilter::Pinned, true);
    let caption = two.label();
    assert!(caption.contains(SidebarSessionFilter::Running.label()));
    assert!(caption.contains(SidebarSessionFilter::Pinned.label()));

    // "All sessions" is the empty set that the rest of the surface clears
    // to when it is chosen.
    two.toggle(SidebarSessionFilter::Running, false);
    two.toggle(SidebarSessionFilter::Pinned, false);
    assert_eq!(two, SidebarSessionFilters::default());
    assert_eq!(two.label(), SidebarSessionFilters::all_label());
}

/// "Today's sessions" narrows to sessions created or messaged on today's
/// local calendar day, ignoring metadata-only updates, and intersects with
/// any checked posture filters.
#[test]
fn the_today_session_filter_keeps_todays_sessions_and_intersects_postures() {
    let now = chrono::Local::now();
    let today = now.date_naive();
    let today_ms = now.timestamp_millis();
    let yesterday_ms = (now - chrono::Duration::days(1)).timestamp_millis();

    let empty = BTreeSet::new();
    let filters = |options: &[SidebarSessionFilter]| {
        let mut set = SidebarSessionFilters::default();
        for &option in options {
            set.toggle(option, true);
        }
        set
    };

    let make_session =
        |id: &str, title: &str, created_at_ms: i64, last_message_at_ms: i64, updated_at_ms: i64| {
            AgentSession {
                id: VibexSessionId::parse(id).expect("session id"),
                title: title.into(),
                project_id: ProjectId::parse("project_filter").expect("project id"),
                workspace_id: WorkspaceId::new(),
                workspace_root: "/tmp/vibex-filter".into(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: AgentId::parse("codex").unwrap(),
                state: AgentSessionState::Idle,
                safety: AgentSessionSafety::workspace_write_ask_on_risk(),
                created_at_ms,
                updated_at_ms,
                last_message_at_ms,
                archived_at_ms: None,
                deleted_at_ms: None,
                tools: Default::default(),
                transport: vibex_core::SessionTransport::Acp,
                terminal: None,
            }
        };

    let created_today = make_session(
        "session_today_created",
        "Created today",
        today_ms,
        0,
        today_ms,
    );
    let active_today = make_session(
        "session_today_active",
        "Active today",
        yesterday_ms,
        today_ms,
        today_ms,
    );
    // Metadata updates alone do not make an older session count as today's.
    let yesterday = make_session(
        "session_yesterday",
        "Yesterday",
        yesterday_ms,
        yesterday_ms,
        today_ms,
    );
    let unset = make_session("session_unset", "Unset", 0, 0, 0);

    let today_only = filters(&[SidebarSessionFilter::Today]);
    assert!(today_only.narrowed());
    assert_eq!(today_only.label(), SidebarSessionFilter::Today.label());
    assert!(sidebar_session_matches_filter_on_date(
        &created_today,
        today_only,
        AgentSessionState::Idle,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &active_today,
        today_only,
        AgentSessionState::Running,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
    assert!(!sidebar_session_matches_filter_on_date(
        &yesterday,
        today_only,
        AgentSessionState::Running,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
    assert!(!sidebar_session_matches_filter_on_date(
        &unset,
        today_only,
        AgentSessionState::Idle,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));

    // Today intersects with checked postures while checked postures remain a union.
    let today_and_postures = filters(&[
        SidebarSessionFilter::Today,
        SidebarSessionFilter::Running,
        SidebarSessionFilter::Failed,
    ]);
    assert!(!sidebar_session_matches_filter_on_date(
        &created_today,
        today_and_postures,
        AgentSessionState::Idle,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &active_today,
        today_and_postures,
        AgentSessionState::Running,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &created_today,
        today_and_postures,
        AgentSessionState::Error,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
    assert!(!sidebar_session_matches_filter_on_date(
        &yesterday,
        today_and_postures,
        AgentSessionState::Running,
        &empty,
        &empty,
        SidebarSessionControlKind::user_only(),
        today,
    ));
}

/// "User sessions" and "Bot sessions" are mutually exclusive control-scope
/// toggles that intersect with `Today` and checked posture filters, and
/// classify sessions by active Bot control vs. Bot creation/control.
#[test]
fn the_user_and_bot_session_filters_classify_control_and_origin() {
    let now = chrono::Local::now();
    let today = now.date_naive();
    let today_ms = now.timestamp_millis();
    let empty = BTreeSet::new();

    let session = AgentSession {
        id: VibexSessionId::parse("session_control_scope").expect("session id"),
        title: "Control scope".into(),
        project_id: ProjectId::parse("project_filter").expect("project id"),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/tmp/vibex-filter".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: today_ms,
        updated_at_ms: today_ms,
        last_message_at_ms: today_ms,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };

    // Checking one control-scope filter clears the other while keeping postures intact.
    let mut scope = SidebarSessionFilters::default();
    scope.toggle(SidebarSessionFilter::Running, true);
    scope.toggle(SidebarSessionFilter::UserSessions, true);
    assert!(scope.contains(SidebarSessionFilter::UserSessions));
    assert!(!scope.contains(SidebarSessionFilter::BotSessions));
    assert!(scope.contains(SidebarSessionFilter::Running));

    scope.toggle(SidebarSessionFilter::BotSessions, true);
    assert!(scope.contains(SidebarSessionFilter::BotSessions));
    assert!(!scope.contains(SidebarSessionFilter::UserSessions));
    assert!(scope.contains(SidebarSessionFilter::Running));

    let mut user_only_filter = SidebarSessionFilters::default();
    user_only_filter.toggle(SidebarSessionFilter::UserSessions, true);
    let mut bot_only_filter = SidebarSessionFilters::default();
    bot_only_filter.toggle(SidebarSessionFilter::BotSessions, true);

    // 1. Plain user session (not Bot-created, not Bot-controlled).
    let plain_user = SidebarSessionControlKind::from_bot_flags(false, false);
    assert!(sidebar_session_matches_filter_on_date(
        &session,
        user_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        plain_user,
        today,
    ));
    assert!(!sidebar_session_matches_filter_on_date(
        &session,
        bot_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        plain_user,
        today,
    ));

    // 2. Bot-created & actively Bot-controlled session.
    let bot_active = SidebarSessionControlKind::from_bot_flags(true, true);
    assert!(!sidebar_session_matches_filter_on_date(
        &session,
        user_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        bot_active,
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &session,
        bot_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        bot_active,
        today,
    ));

    // 3. User-created session currently handed over to a Bot (actively Bot-controlled).
    let user_handed_to_bot = SidebarSessionControlKind::from_bot_flags(false, true);
    assert!(!sidebar_session_matches_filter_on_date(
        &session,
        user_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        user_handed_to_bot,
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &session,
        bot_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        user_handed_to_bot,
        today,
    ));

    // 4. Bot-created session whose control was returned to the user (paused/released).
    // Appears in User sessions (currently user-controlled) AND Bot sessions (Bot-created).
    let bot_created_user_controlled = SidebarSessionControlKind::from_bot_flags(true, false);
    assert!(sidebar_session_matches_filter_on_date(
        &session,
        user_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        bot_created_user_controlled,
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &session,
        bot_only_filter,
        AgentSessionState::Idle,
        &empty,
        &empty,
        bot_created_user_controlled,
        today,
    ));

    // 5. Control scope intersects with checked posture filters.
    let mut bot_running = SidebarSessionFilters::default();
    bot_running.toggle(SidebarSessionFilter::BotSessions, true);
    bot_running.toggle(SidebarSessionFilter::Running, true);
    assert!(!sidebar_session_matches_filter_on_date(
        &session,
        bot_running,
        AgentSessionState::Idle,
        &empty,
        &empty,
        bot_active,
        today,
    ));
    assert!(sidebar_session_matches_filter_on_date(
        &session,
        bot_running,
        AgentSessionState::Running,
        &empty,
        &empty,
        bot_active,
        today,
    ));
    assert!(!sidebar_session_matches_filter_on_date(
        &session,
        bot_running,
        AgentSessionState::Running,
        &empty,
        &empty,
        plain_user,
        today,
    ));
}

/// Narrowing the column drops the rows it hides from a batch selection: an
/// action on a row the reader cannot see is the one state the column could
/// not explain.
#[test]
fn the_session_filter_prunes_a_selection_it_hides() {
    let source = crate::app::app_source();
    let setter = source
        .split_once("    fn set_sidebar_session_filter(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_all_batch_sessions("))
        .map(|(body, _)| body)
        .expect("the session filter setter should remain inspectable");

    let filtered = setter
        .find(".sidebar_filtered_groups()")
        .expect("the filter should prune against the rows it leaves visible");
    let select = setter
        .find("self.sidebar_state\n                .selected_ids")
        .expect("the batch selection should be pruned");
    let group_selection = setter
        .find("self.sidebar_move_selected_items.retain")
        .expect("the shift/ctrl selection should be pruned");
    assert!(filtered < select && select < group_selection);
    assert!(setter.contains("if filters.narrowed()"));
    assert!(setter.contains("self.publish_sidebar_invalidation();"));

    // The render path paints the filtered projection, and the empty row
    // names the checked postures instead of claiming the project has no
    // sessions.
    let render = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("the sidebar renderer should remain inspectable");
    assert!(render.contains("self.sidebar_filtered_groups()"));
    assert!(render.contains("self.render_sidebar_session_filter_popover("));
    assert!(render.contains("Button::new(\"sidebar-clear-session-filter\")"));
    assert!(render.contains("self.sidebar_session_filter.label()"));

    // The filter is a checklist surface, not the old one-shot menu: it
    // stays open across rows, shows every checked posture, and latches the
    // hover preview like the column's other popups.
    let filter_surface = source
        .split_once("    fn render_sidebar_session_filter_popover(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar("))
        .map(|(body, _)| body)
        .expect("the filter surface should remain inspectable");
    assert!(filter_surface.contains("Popover::new("));
    assert!(filter_surface.contains("Button::new(\"sidebar-session-filter\")"));
    assert!(filter_surface.contains("Checkbox::new(\"sidebar-session-filter-all\")"));
    assert!(filter_surface.contains("for filter in SidebarSessionFilter::ALL"));
    assert!(filter_surface.contains(".checked(filters.contains(filter))"));
    assert!(filter_surface.contains("this.toggle_sidebar_session_filter(filter, *checked, cx)"));
    assert!(filter_surface.contains("clear_sidebar_session_filters"));
    assert!(filter_surface.contains(".when(filters.narrowed(), |button| button.selected(true))"));
    assert!(filter_surface.contains("begin_sidebar_menu_hover"));
    assert!(filter_surface.contains("end_sidebar_menu_hover"));
    assert!(!filter_surface.contains(".dropdown_menu("));

    // The same surface carries the single-select sort section.
    assert!(filter_surface.contains("RadioGroup::new(\"sidebar-session-sort\")"));
    assert!(filter_surface.contains("SidebarSessionSort::ALL"));
    assert!(filter_surface.contains("this.set_sidebar_session_sort(sort, cx)"));
    assert!(filter_surface.contains("sidebar_session_sort_label(option)"));
    assert!(filter_surface.contains("locale::text(\"Sort by\", \"排序\", \"排序\")"));
}

/// The sort is a persisted view preference, and it only rearranges the
/// session rows: projects and worktrees keep their own order.
#[test]
fn the_session_sort_is_persisted_and_leaves_project_order_alone() {
    let source = crate::app::app_source();
    let setter = source
        .split_once("    fn set_sidebar_session_sort(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_all_batch_sessions("))
        .map(|(body, _)| body)
        .expect("the session sort setter should remain inspectable");
    assert!(setter.contains("self.ui_state.sidebar.session_sort = sort;"));
    assert!(setter.contains("self.queue_ui_state();"));
    assert!(setter.contains("self.invalidate_sidebar_projection_cache();"));
    assert!(setter.contains("self.publish_sidebar_invalidation();"));

    // The projection receives the mode, so only session bands move.
    assert!(source.contains("sidebar_project_projections_with_workspace_order_and_sort("));
    assert!(source.contains("self.ui_state.sidebar.session_sort,"));

    // Reconciliation persists the manual band, so looking at another sort
    // never rewrites the arrangement the reader dragged.
    assert!(
        source.contains("self.ordered_sidebar_session_projects_by(SidebarSessionSort::Manual);")
    );

    // A drop switches to the manual order it just produced; a field sort
    // would otherwise undo the gesture on the next projection.
    assert!(source.contains("self.ui_state.sidebar.session_sort = SidebarSessionSort::Manual;"));
}

#[test]
fn parallel_session_turns_restore_selected_pending_state_independently() {
    let source = crate::app::app_source();
    assert!(source.contains("pending_agent_turn_session_ids: BTreeSet<String>"));

    let pending_state = source
        .split_once("    fn session_turn_pending(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sidebar_workspace_groups("))
        .map(|(body, _)| body)
        .expect("per-session pending state should remain inspectable");
    assert!(pending_state.contains(".insert(session_id.as_str().to_string())"));
    assert!(pending_state.contains(".remove(session_id.as_str())"));
    assert!(pending_state.contains("self.selected_session_id.as_ref() == Some(session_id)"));

    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(
        selection.contains("self.agent_turn_pending = self.session_turn_pending(&session_id);")
    );
    assert!(!selection.contains("self.agent_turn_pending = false;"));
}

/// Every session's composer has its own textarea, so no pane can type into
/// another session's draft; the per-session store outside the view cache is
/// what keeps that draft when the view itself is evicted.
#[test]
fn composer_drafts_live_in_their_sessions_own_textarea() {
    let source = crate::app::app_source();
    let view = source
        .split_once("pub struct SessionView {")
        .and_then(|(_, tail)| tail.split_once("\n}"))
        .map(|(body, _)| body)
        .expect("the session view should remain inspectable");
    assert!(view.contains("composer_input: Option<Entity<TextareaState>>"));
    assert!(view.contains("composer_attachments: Vec<InlineComposerAttachment>"));
    assert!(view.contains("composer_subscription: Option<Subscription>"));
    assert!(view.contains("composer_history: ComposerHistoryState"));
    assert!(!view.contains("composer_input_session_id"));
    assert!(!view.contains("composer_session_drafts"));

    let ensure = source
        .split_once("    fn ensure_composer_input(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether `session_id` already owns a view"))
        .map(|(body, _)| body)
        .expect("composer input creation should remain inspectable");
    assert!(ensure.contains("self.composer_input = Some(input.clone());"));
    assert!(ensure.contains("subscribe_composer_input(&input, session_id, window, cx)"));

    // The shared composer subscription is created once per textarea, and it
    // never parks one session's text under another session's key.
    let factory = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| tail.split_once("\n/// Field access on the workbench"))
        .map(|(body, _)| body)
        .expect("composer subscription factory should remain inspectable");
    assert!(factory.contains("cx.subscribe_in(input, window"));
    assert!(!factory.contains("composer_input_syncing"));
}

/// Switching between two sessions with different unsent text must show each
/// Composer its own draft, and returning to the first must restore exactly
/// what was left there.
#[test]
fn composer_drafts_are_scoped_to_their_session_across_a_switch() {
    let draft = |text: &str| ComposerDraft {
        content: InputContent::new(text),
        attachments: Vec::new(),
        command_entry: None,
        attachment_serial: 0,
        schedule: None,
    };
    let mut drafts = ComposerDraftStore::default();
    drafts.save("session-one", draft("first draft"));
    drafts.save("session-two", draft("second draft"));

    // Each session restores its own text, never the other's.
    assert_eq!(
        drafts
            .get("session-one")
            .map(|draft| draft.content.text().to_string()),
        Some("first draft".to_string())
    );
    assert_eq!(
        drafts
            .get("session-two")
            .map(|draft| draft.content.text().to_string()),
        Some("second draft".to_string())
    );

    // Sending consumes exactly the session it was sent from.
    assert!(drafts.consume("session-one").is_some());
    assert!(drafts.get("session-one").is_none());
    assert_eq!(
        drafts
            .get("session-two")
            .map(|draft| draft.content.text().to_string()),
        Some("second draft".to_string())
    );

    // Deleting a session takes its draft with it.
    drafts.retain(|session_id| session_id != "session-two");
    assert!(drafts.get("session-two").is_none());
}

#[gpui::test]
fn composer_subscription_survives_authority_switch_roundtrip(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let make_session = |sid: &VibexSessionId, proj: &str, ws: &str, title: &str| AgentSession {
        id: sid.clone(),
        title: title.into(),
        project_id: ProjectId::parse(proj).unwrap(),
        workspace_id: vibex_core::WorkspaceId::parse(ws).unwrap(),
        workspace_root: "/workspace/vibex".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 100,
        updated_at_ms: 200,
        last_message_at_ms: 250,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };

    let local_sid = VibexSessionId::parse("session_local_roundtrip").unwrap();
    let remote_sid = VibexSessionId::parse("session_remote_roundtrip").unwrap();

    // 1. Seed a local session with an unsent draft in its composer textarea.
    let local_input = workbench.update_in(cx, |this, window, cx| {
        this.sessions = vec![make_session(
            &local_sid,
            "project_local",
            "workspace_local",
            "Local Session",
        )];
        this.sessions_loaded = true;
        this.selected_session_id = Some(local_sid.clone());
        this.view_session_id = Some(local_sid.clone());
        this.view.composer_input = None;
        this.view.composer_subscription = None;
        let input = this.ensure_composer_input(window, cx);
        assert!(this.view.composer_subscription.is_some());
        input
    });
    local_input.update_in(cx, |input, window, cx| {
        input.replace("local hello", window, cx);
    });
    cx.run_until_parked();

    // 2. Switch Local -> Remote: authority reset must not retain an orphan
    //    textarea without its subscription.
    workbench.update_in(cx, |this, window, cx| {
        this.reset_authority_state(cx);
        assert!(
            this.view.composer_input.is_none(),
            "reset_authority_state must not carry a textarea across authorities"
        );
        assert!(
            this.view.composer_subscription.is_none(),
            "reset_authority_state must clear composer_subscription with composer_input"
        );

        // Simulate opening a remote session and typing into its composer.
        this.activate_sidebar_authority("server:dev-roundtrip", cx);
        this.sessions = vec![make_session(
            &remote_sid,
            "project_remote",
            "workspace_remote",
            "Remote Session",
        )];
        this.sessions_loaded = true;
        this.selected_session_id = Some(remote_sid.clone());
        this.view_session_id = Some(remote_sid.clone());
        let remote_input = this.ensure_composer_input(window, cx);
        remote_input.update(cx, |input, cx| input.replace("remote text", window, cx));
    });
    cx.run_until_parked();

    // 3. Switch Remote -> Local: restoring the parked local workbench must
    //    give the local session a fresh subscribed textarea with its own
    //    draft (never the remote textarea with a dropped subscription).
    let restored_input = workbench.update_in(cx, |this, window, cx| {
        this.reset_authority_state(cx);
        this.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);
        assert!(this.restore_authority_workbench_state(SidebarUiState::LOCAL_AUTHORITY, cx));
        assert_eq!(this.view_session_id.as_ref(), Some(&local_sid));
        assert!(
            this.view.composer_input.is_none(),
            "restored view must recreate its textarea on demand"
        );
        let input = this.ensure_composer_input(window, cx);
        assert!(
            this.view.composer_subscription.is_some(),
            "restored local composer must have a live InputEvent subscription"
        );
        assert_eq!(input.read(cx).value(), "local hello");
        input
    });

    // 4. Typing into the restored local composer must drive the live
    //    subscription and persist the updated draft under the local session.
    restored_input.update_in(cx, |input, window, cx| {
        input.replace(" world", window, cx);
    });
    cx.run_until_parked();

    workbench.read_with(cx, |this, _| {
        assert_eq!(
            this.composer_drafts
                .get(local_sid.as_str())
                .map(|draft| draft.content.text().to_string()),
            Some("local hello world".to_string()),
            "live subscription on restored local composer must handle InputEvent::Change"
        );
    });
}

#[gpui::test]
fn authority_switch_parks_workspace_layout_owner_and_restores_preview_visibility(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    workbench.update(cx, |this, cx| {
        // Instance A has the editor preview panel open under `workspace_a`.
        this.workspace_layout_owner = Some("workspace_a".to_string());
        this.ui_state.workbench.preview_visible = true;
        this.ui_state.workbench.right_rail_visible = true;

        // Switching away parks Instance A's layout and clears the live owner
        // so Instance B cannot overwrite or inherit A's panel visibility.
        this.reset_authority_state(cx);
        assert_eq!(this.workspace_layout_owner, None);
        assert!(!this.ui_state.workbench.preview_visible);
        assert!(
            this.ui_state
                .workspace_layouts
                .get("workspace_a")
                .is_some_and(|layout| layout.preview_visible && layout.right_rail_visible)
        );

        // Even if Instance B stays closed (or collapses its panel), returning
        // to Instance A restores A's open preview panel.
        this.switch_workspace_layout_owner(Some("workspace_a".to_string()), cx);
        assert!(this.ui_state.workbench.preview_visible);
        assert!(this.ui_state.workbench.right_rail_visible);
    });
}

/// A picked reference is an atomic token, not plain text: the draft keeps
/// the token so a restored composer still edits it as one unit.
#[test]
fn composer_draft_keeps_reference_tokens() {
    let text = "@src/file.rs";
    let content = InputContent::new(text)
        .with_token(
            0..text.len(),
            InlineToken::new("reference:file:src/file.rs", text),
        )
        .expect("the reference token should match its text");
    let mut drafts = ComposerDraftStore::default();
    drafts.save(
        "session-one",
        ComposerDraft {
            content,
            attachments: Vec::new(),
            command_entry: None,
            attachment_serial: 0,
            schedule: None,
        },
    );

    let saved = drafts.get("session-one").unwrap();
    assert_eq!(saved.content.text().as_ref(), text);
    assert_eq!(saved.content.tokens().len(), 1);
    assert_eq!(
        saved.content.tokens()[0].token().id().as_ref(),
        "reference:file:src/file.rs"
    );
}

#[test]
fn composer_draft_keeps_only_the_attachments_still_in_its_text() {
    let marker = inline_composer_attachment_marker(3);
    let attachment = InlineComposerAttachment {
        attachment: ComposerAttachment {
            id: "attachment:3".into(),
            label: "notes.txt".into(),
            path: Some("/tmp/notes.txt".into()),
            mime_type: None,
        },
        marker: marker.clone(),
    };
    let mut drafts = ComposerDraftStore::default();
    drafts.save(
        "session-one",
        ComposerDraft {
            content: InputContent::new(format!("review {marker}")),
            attachments: vec![attachment.clone()],
            command_entry: None,
            attachment_serial: 3,
            schedule: None,
        },
    );
    let saved = drafts.get("session-one").unwrap();
    assert_eq!(saved.attachments.len(), 1);
    assert_eq!(saved.attachment_serial, 3);

    // The reader deleted the marker; the file must not come back with the
    // draft.
    drafts.save(
        "session-one",
        ComposerDraft {
            content: InputContent::new("review"),
            attachments: vec![attachment],
            command_entry: None,
            attachment_serial: 3,
            schedule: None,
        },
    );
    assert!(drafts.get("session-one").unwrap().attachments.is_empty());

    // Whitespace with nothing attached is not a draft.
    drafts.save(
        "session-one",
        ComposerDraft {
            content: InputContent::new("   "),
            attachments: Vec::new(),
            command_entry: None,
            attachment_serial: 3,
            schedule: None,
        },
    );
    assert!(drafts.get("session-one").is_none());
}

/// The store only works if the workbench actually saves on every edit, saves
/// before a switch, restores when a textarea is built, consumes on send and
/// forgets with the session.
#[test]
fn composer_drafts_are_saved_restored_consumed_and_deleted() {
    let source = crate::app::app_source();

    let ensure = source
        .split_once("    fn ensure_composer_input(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether `session_id` already owns a view"))
        .map(|(body, _)| body)
        .expect("composer input creation should remain inspectable");
    assert!(ensure.contains("self.restore_composer_draft(&session_id, &input, window, cx);"));

    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(selection.contains("self.remember_composer_draft(cx);"));

    let factory = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| tail.split_once("\n/// Field access on the workbench"))
        .map(|(body, _)| body)
        .expect("composer subscription factory should remain inspectable");
    assert!(factory.contains("this.remember_composer_draft(cx);"));

    let take = source
        .split_once("    fn take_composer_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Remote twin of [`Self::take_composer_message`]")
        })
        .map(|(body, _)| body)
        .expect("composer submission should remain inspectable");
    assert!(take.contains("self.composer_drafts.consume(message.session_id.as_str());"));

    let take_remote = source
        .split_once("    fn take_composer_message_remote(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_immediate_delegation("))
        .map(|(body, _)| body)
        .expect("remote composer submission should remain inspectable");
    assert!(take_remote.contains("self.composer_drafts.consume(message.session_id.as_str());"));

    let removal = source
        .split_once("    fn forget_session_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn confirm_delete_project("))
        .map(|(body, _)| body)
        .expect("session removal should remain inspectable");
    assert!(removal.contains("self.composer_drafts"));
    assert!(removal.contains(".retain(|session_id| !session_ids.contains(session_id));"));
}

/// A terminal-mode session draws its own surface instead of an empty
/// timeline, and an ACP session keeps the timeline it had.
#[test]
fn a_terminal_session_takes_the_column_and_the_timeline_keeps_the_rest() {
    let source = crate::app::app_source();
    let page = source
        .split_once("    fn render_column_page(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_shell("))
        .map(|(body, _)| body)
        .expect("the column page should remain inspectable");
    let terminal = page
        .find("AgentSession::is_terminal")
        .expect("a terminal session must be recognized before the timeline arm");
    let timeline = page
        .find("ensure_timeline_view(cx)")
        .expect("an ACP session still renders the timeline");
    assert!(terminal < timeline);
    assert!(page.contains("ensure_session_terminal_view(cx)"));
    // The duel overlay wraps every arm, including the terminal one.
    assert!(page.contains("crate::arena::session_surface(&self.session_companion, page, cx)"));
}

/// The session page's terminal is held at the workbench, not in the session
/// view cache.
///
/// `SessionView` is an LRU that drops the coldest conversation, and a
/// dropped `TerminalSurface` closes the PTY it was handed. Keeping the two
/// apart is what lets a reader switch sessions without stopping the Agent.
#[test]
fn a_session_terminal_survives_the_session_view_cache() {
    let source = crate::app::app_source();
    let view = source
        .split_once("pub struct SessionView {")
        .and_then(|(_, tail)| tail.split_once("\nstruct SessionGroupPaneView"))
        .map(|(body, _)| body)
        .expect("the session view should remain inspectable");
    assert!(!view.contains("session_terminal_surfaces"));
    assert!(
        source.contains("session_terminal_surfaces: BTreeMap<String, Entity<TerminalSurface>>")
    );
    assert!(source.contains("fn sync_session_terminal_surface_activity("));
    // The surface must not own its process: the session owns it, so a
    // surface rebuilt for a page change cannot stop the Agent.
    assert!(
        source.contains("from_session_shared_session_with_transport")
            || include_str!("../../terminal_surface.rs")
                .contains("from_session_shared_session_with_transport")
    );
}

/// A terminal-mode page takes the keyboard when it opens.
///
/// The sidebar row focuses itself on click, so without this hand-off the
/// Agent's TUI is visible but every keystroke still goes to the session
/// list until the reader clicks the grid.
#[test]
fn a_terminal_session_page_claims_the_keyboard() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let sync = source
        .split_once("    fn sync_session_terminal_surface_activity(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("the activity sync should remain inspectable");
    assert!(
        sync.contains("self.session_terminal_focus_request = selected;"),
        "activating the selected terminal page must hand it the keyboard"
    );
    let page = source
        .split_once("    fn render_session_terminal_body(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// What the page shows when the session has no running PTY.")
        })
        .map(|(body, _)| body)
        .expect("the terminal page body should remain inspectable");
    assert!(page.contains("self.session_terminal_focus_request.as_deref() == Some(key.as_str())"));
    assert!(page.contains("surface.focus_input(window, cx)"));
    let select = source
        .split_once("    fn select_session(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Selects the session named by a clicked system notification.")
        })
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(
        select.contains("AgentSession::is_terminal"),
        "a selected terminal session must ask its page for the keyboard"
    );
    assert!(select.contains("self.session_terminal_focus_request"));
}

/// The new-session page offers terminal mode only for an Agent this release
/// verified, and an Agent without one draws no switch at all.
///
/// The switch itself is the component's "Filling Space" segmented tab bar:
/// both modes are one control, and each tab takes an equal share of the bar
/// so the pair reads as a choice rather than two unrelated buttons.
#[test]
fn the_new_session_transport_switch_is_absent_without_terminal_mode() {
    let source = crate::app::app_source();
    let switch = source
        .split_once("    fn render_new_session_transport_switch(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("the transport switch should remain inspectable");
    assert!(switch.contains("if !new_session_terminal_mode_available(agent_id) {"));
    assert!(switch.contains("return None;"));
    assert!(
        !switch.contains(".disabled("),
        "both segments are runnable, so neither one is drawn disabled"
    );
    assert!(switch.contains("ui_state.session.new_session_transport = mode"));
    // A remembered terminal mode on an unsupported Agent reads as the
    // interface mode, so the visible segment is always the one raised.
    assert!(switch.contains("let current = effective_new_session_transport(stored, agent_id);"));
    // The component's Filling Space recipe is a segmented bar whose tabs
    // each take an equal share of the width.
    assert!(switch.contains("TabBar::new(\"new-session-transport\")"));
    assert!(switch.contains(".segmented()"));
    assert!(switch.contains(".flex_1()"));
    assert!(switch.contains(".selected_index(selected_index)"));
    assert!(switch.contains(".on_click(cx.listener("));
    // The kit's `prefix` slot pins the mark to the leading edge, away from
    // the title it belongs to; the tab's own child keeps them one centred
    // group.
    assert!(switch.contains(".aria_label(label)"));
    assert!(switch.contains("justify_center()"));
    assert!(!switch.contains(".prefix("));
    // Each tab keeps the tooltip that names what the mode gains and gives up.
    assert!(switch.contains("Tooltip::new(tooltip.clone())"));
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("the new-session panel should remain inspectable");
    assert!(panel.contains(".when_some(transport_switch"));
}

/// Both interfaces have to exist before the page offers a choice between
/// them, so an Agent without a verified terminal gets no switch.
#[test]
fn only_agents_with_a_terminal_mode_get_the_transport_switch() {
    let claude = AgentId::parse("claude").unwrap();
    let codex = AgentId::parse("codex").unwrap();
    let deepseek = AgentId::parse("deepseek-harness").unwrap();
    assert!(new_session_terminal_mode_available(Some(&claude)));
    assert!(new_session_terminal_mode_available(Some(&codex)));
    assert!(!new_session_terminal_mode_available(Some(&deepseek)));
    assert!(
        !new_session_terminal_mode_available(None),
        "a page with no Agent yet has no second interface to offer"
    );
}

/// Changing the Agent away from a terminal-capable one drops terminal mode.
///
/// The switch disappears for that Agent, but hiding a control does not undo
/// a choice already made. Left alone, the next submit would route an
/// unsupported Agent into a terminal launch and answer "this Agent has no
/// verified terminal mode" for a session the reader asked to open in the
/// ordinary interface.
#[test]
fn changing_the_agent_falls_back_out_of_terminal_mode() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let effective = source
        .split_once("fn effective_new_session_transport(")
        .and_then(|(_, tail)| tail.split_once("\nfn default_new_session_agent_id("))
        .map(|(body, _)| body)
        .expect("the effective transport should remain inspectable");
    assert!(effective.contains("new_session_terminal_mode_available(agent_id)"));
    assert!(effective.contains("NewSessionTransport::Acp"));
    let reconcile = source
        .split_once("    fn reconcile_new_session_transport(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_new_session_runtime("))
        .map(|(body, _)| body)
        .expect("the transport reconciliation should remain inspectable");
    assert!(reconcile.contains("effective_new_session_transport("));
    assert!(reconcile.contains("new_session_transport = NewSessionTransport::Acp"));
    // Both ways of choosing an Agent reconcile.
    assert_eq!(
        source
            .matches("self.reconcile_new_session_transport(Some(")
            .count(),
        2,
        "every Agent choice has to reconcile the transport"
    );
    // The Agent is also assigned automatically — when the catalog resolves
    // its selection and when the page opens — so those paths reconcile too.
    let runtime_selection = source
        .split_once("    fn reconcile_new_session_runtime_selection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn preferred_new_session_runtime_for_agent("))
        .map(|(body, _)| body)
        .expect("the runtime selection reconciliation should remain inspectable");
    assert!(runtime_selection.contains("let agent_id = self.new_session_agent_id.clone();"));
    assert!(runtime_selection.contains("self.reconcile_new_session_transport(agent_id.as_ref());"));
    let open = source
        .split_once("    fn open_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_submitted_new_session_draft("))
        .map(|(body, _)| body)
        .expect("opening the new-session page should remain inspectable");
    assert!(open.contains("let agent_id = self.new_session_agent_id.clone();"));
    assert!(open.contains("self.reconcile_new_session_transport(agent_id.as_ref());"));
    // And the submit path re-checks rather than trusting the page state.
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    assert!(
        submit.contains(
            "if vibex_core::terminal_session_support(&selection.agent_id).is_supported()"
        ),
        "a stale terminal choice must not reach the terminal launch"
    );
}

/// A remembered terminal mode is never drawn for an Agent that cannot run
/// one.
///
/// The switch paints a disabled segment without its raised style, so drawing
/// the stored mode directly left both halves flat: the interface half was
/// not selected and the terminal half could not look selected. The effective
/// choice also keeps the terminal prompt mark off that Agent's composer.
#[test]
fn a_remembered_terminal_mode_falls_back_before_it_is_drawn() {
    let claude = AgentId::parse("claude").unwrap();
    let deepseek = AgentId::parse("deepseek-harness").unwrap();
    assert_eq!(
        effective_new_session_transport(NewSessionTransport::Terminal, Some(&claude)),
        NewSessionTransport::Terminal
    );
    assert_eq!(
        effective_new_session_transport(NewSessionTransport::Terminal, Some(&deepseek)),
        NewSessionTransport::Acp,
        "an unsupported terminal mode reads as the interface mode"
    );
    assert_eq!(
        effective_new_session_transport(NewSessionTransport::Acp, Some(&deepseek)),
        NewSessionTransport::Acp
    );
    assert_eq!(
        effective_new_session_transport(NewSessionTransport::Terminal, None),
        NewSessionTransport::Acp,
        "an unknown Agent cannot offer a terminal either"
    );
}

/// A restart drops the surface bound to the old terminal.
///
/// The restart replaces the PTY, so the surface that was attached to the
/// previous terminal id can only show the dead grid it was killed in. Keeping
/// it left the content frozen until a resize forced a fresh snapshot; dropping
/// it makes the page build one for the new terminal and re-attach polling.
#[test]
fn a_restart_drops_the_surface_bound_to_the_old_terminal() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let restart = source
        .split_once("    fn restart_terminal_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_session_terminal_surface_activity("))
        .map(|(body, _)| body)
        .expect("the restart handler should remain inspectable");
    assert!(
        restart.contains("this.session_terminal_surfaces.remove(&key)"),
        "the old surface has to go, or it keeps showing the dead grid"
    );
    assert!(restart.contains("this.active_session_terminal_ids.remove(key.as_str())"));
}

/// A snapshot without terminal facts does not erase a known link.
///
/// The link cannot be withdrawn — a session is terminal-mode or it is not —
/// so a snapshot that arrives without it is a read that did not join the
/// table, not the authority saying the PTY is gone. Replacing a known link
/// with nothing is what made the terminal appear and vanish one frame after
/// creation.
#[test]
fn a_snapshot_without_terminal_facts_keeps_the_known_link() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let retain = source
        .split_once("    fn retain_known_terminal_link(")
        .and_then(|(_, tail)| tail.split_once("\n    fn upsert_session_snapshot("))
        .map(|(body, _)| body)
        .expect("the retention rule should remain inspectable");
    assert!(retain.contains("if session.terminal.is_some() || !session.is_terminal()"));
    assert!(retain.contains("session.terminal = known;"));

    // Both row sources keep it: the live snapshot and the list read, which
    // replaces every row at once.
    assert!(
        source.contains("let session = self.retain_known_terminal_link(session);"),
        "the live snapshot path must keep a known link"
    );
    assert!(
        source.contains("let session = this.retain_known_terminal_link(session);"),
        "the authoritative list must keep a known link"
    );
}

/// A session whose Agent ended shows its end, not the dead grid.
///
/// The link survives a quit on purpose — it is what lets the page offer a
/// restart — so answering from the link first kept drawing the exited
/// terminal, and the reader never saw that the Agent was gone.
#[test]
fn an_ended_terminal_session_is_answered_before_its_surface() {
    let source = crate::app::app_source();
    let page = source
        .split_once("    fn render_session_terminal_body(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// What the page shows when the session has no running PTY.")
        })
        .map(|(body, _)| body)
        .expect("the terminal page body should remain inspectable");
    let ended = page
        .find("vibex_core::AgentSessionState::Closed")
        .expect("the page must recognize an ended session");
    let link = page
        .find("let terminal_id = session")
        .expect("the page still reads the link");
    assert!(
        ended < link,
        "an ended session must be answered before the terminal link is consulted"
    );
    assert!(page.contains("render_session_terminal_placeholder(&session, cx)"));
}

/// A terminal-mode session embeds its grid as a rounded window.
///
/// The frame is what separates the Agent's own TUI from the workbench around
/// it: the page keeps a gutter of its tone on every side, the window clips
/// its contents to a radius, and the page draws no header — the session's
/// title already rides the title bar above it.
#[test]
fn a_terminal_session_is_framed_as_an_embedded_window() {
    let source = crate::app::app_source();
    let page = source
        .split_once("    fn render_session_terminal_page(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The surface the page frames"))
        .map(|(body, _)| body)
        .expect("the terminal page should remain inspectable");
    let window = page
        .split_once("\"session-terminal-window\"")
        .expect("the page embeds the grid in its own window");
    let frame = window.0;
    let embedded = window.1;
    assert!(
        frame.contains(".p(px(SESSION_TERMINAL_FRAME_INSET))"),
        "the page keeps a gutter of its own tone around the window"
    );
    assert!(
        frame.contains(".bg(cx.theme().sidebar)"),
        "the gutter is the sidebar's tone, so the window reads as inset"
    );
    assert!(
        embedded.contains(".overflow_hidden()"),
        "the window must clip its contents to its radius"
    );
    assert!(
        embedded.contains(".rounded(px(SESSION_TERMINAL_WINDOW_RADIUS))"),
        "the embedded window's corners are rounded"
    );
    assert!(
        frame.contains("let window_fill = cx.theme().background;")
            && embedded.contains(".bg(window_fill)"),
        "the window owns the fill the grid's default cells stand on"
    );
    assert!(
        !page.contains("session-terminal-header"),
        "the page must not draw a second header for a title the bar already shows"
    );
}

/// The transport lives on the workspace row, not inside the prompt box.
///
/// It answers "who owns the interface", which is not another "where does
/// this run" control, so it sits opposite the workspace menus rather than
/// taking a slot beside the model picker.
#[test]
fn the_transport_switch_sits_on_the_workspace_row() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("the new-session panel should remain inspectable");
    // It is composed into the workspace row, after the tool toggles.
    let workspace_row = panel
        .split_once("let workspace_controls = v_flex()")
        .and_then(|(_, tail)| tail.split_once("\n        let worktree_form_valid"))
        .map(|(body, _)| body)
        .expect("the workspace row should remain inspectable");
    assert!(workspace_row.contains(".when_some(transport_switch"));
    // And it no longer shares a row with the model/reasoning controllers.
    let runtime_row = panel
        .split_once("new-session-runtime-controls-cascade")
        .map(|(_, tail)| tail)
        .expect("the runtime cascade should still exist");
    assert!(
        !runtime_row
            .split("new-session-submit")
            .next()
            .unwrap_or_default()
            .contains("transport_switch"),
        "the prompt box must not host the transport switch"
    );
}

/// Choosing terminal mode restyles the prompt box as a command line.
///
/// The reader has to be able to tell which interface they are creating
/// before they create it, so the box itself says: terminal surface, a title
/// strip naming the checkout, the code face, and a prompt marker — while
/// keeping the page's own silhouette so the layout does not jump.
#[test]
fn terminal_mode_restyles_the_prompt_box() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("the new-session panel should remain inspectable");
    assert!(panel.contains("let terminal_transport = effective_new_session_transport("));
    assert!(panel.contains(".is_terminal();"));
    assert!(panel.contains(".when(terminal_transport, |this| {"));
    // The box itself does not change between modes: a box that repaints its
    // surface, border and padding moved the input and the send button every
    // time the reader switched.
    assert!(!panel.contains("bg(terminal_surface_color)"));
    assert!(!panel.contains(".when(!terminal_transport, |this| {"));
    assert!(!panel.contains("new-session-terminal-title"));
    // The mark is a sibling of the input in the same row, so the row's own
    // top alignment puts it on the first text line — no absolute maths, and
    // no layout of its own to shift anything.
    assert!(panel.contains(".child(\"❯\")"));
    assert!(!panel.contains("this.pl(px(18.0))"));
    assert!(panel.contains("// The mark is a sibling of the input"));
    // The silhouette is the page's in both modes.
    assert!(panel.contains(".rounded(px(20.0))"));
    assert!(panel.contains("bg(card_color)"));
    // The code face, so the prompt reads as a command line.
    assert!(panel.contains("prompt_font.clone()"));
    // Both modes keep their controls: the box is only restyled.
    assert!(panel.contains("new-session-toggle-expanded"));
    assert!(panel.contains("new-session-submit"));
}

/// Submitting in terminal mode never composes an ACP create request.
#[test]
fn terminal_mode_submission_skips_the_acp_creation_request() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let branch = submit
        .find("if self.ui_state.session.new_session_transport.is_terminal()")
        .expect("terminal mode must branch before the ACP request is built");
    let acp_request = submit
        .find("let create_request = CreateAgentSessionRequest {")
        .expect("the ACP request should still exist for the other mode");
    assert!(branch < acp_request);
    assert!(submit.contains("self.submit_new_terminal_session(&selection.agent_id, window, cx);"));

    let terminal = source
        .split_once("    fn submit_new_terminal_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn submit_new_session("))
        .map(|(body, _)| body)
        .expect("the terminal submission should remain inspectable");
    assert!(terminal.contains("create_terminal_session("));
    // The draft's text belongs to the reader's next terminal prompt, not to
    // a timeline message this path could never deliver.
    assert!(!terminal.contains("send_message"));
    assert!(!terminal.contains("CreateAgentSessionRequest"));
}

/// Each Agent remembers whether the new-session page last chose the Vibex
/// interface or the native terminal, including when running on the CLI's
/// own login without a Provider Profile.
#[test]
fn new_session_transport_is_remembered_per_agent_without_requiring_a_provider_profile() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let reconcile = source
        .split_once("    fn reconcile_new_session_transport(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_new_session_runtime("))
        .map(|(body, _)| body)
        .expect("the transport reconciliation should remain inspectable");
    assert!(
        reconcile.contains("remembered_new_session_transport(agent_id)"),
        "switching Agents or reopening the page must restore the Agent's own remembered transport"
    );
    assert!(
        !reconcile.contains("provider_profile_id().is_some()"),
        "native-login Agents must not be reset to Vibex interface when no Provider Profile is selected"
    );
    let switch = source
        .split_once("    fn render_new_session_transport_switch(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("the transport switch should remain inspectable");
    assert!(switch.contains("remembered_new_session_transport(agent_id)"));
    assert!(switch.contains("new_session_transports_by_agent"));
}

/// A native terminal session created under a folder or session group is
/// filed there and clears the draft just like an ACP session.
#[test]
fn terminal_session_creation_files_into_the_selected_folder_or_group() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let terminal = source
        .split_once("    fn submit_new_terminal_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn submit_new_session("))
        .map(|(body, _)| body)
        .expect("the terminal submission should remain inspectable");
    let upsert = terminal
        .find("this.upsert_session_snapshot(session);")
        .expect("the created terminal session must be registered before filing");
    let file_folder = terminal
        .find("this.file_new_session_in_folder(&session_id);")
        .expect("a folder-targeted terminal session must be filed under its folder");
    let file_group = terminal
        .find("this.file_new_session_in_group(&session_id, cx);")
        .expect("a group-targeted terminal session must join its session group");
    let reconcile = terminal
        .find("this.reconcile_sidebar_state();")
        .expect("the sidebar must reconcile after filing");
    let clear = terminal
        .find("this.clear_submitted_new_session_draft(window, cx);")
        .expect("the submitted draft and filing targets must be cleared after filing");
    assert!(upsert < file_folder && file_folder < file_group && file_group < reconcile);
    assert!(reconcile < clear);
    assert!(
        terminal.contains("this.sync_session_group_focus(&session_id);"),
        "a terminal session created in a group must focus its pane in that group"
    );
}

/// Remote native terminal creation resolves temporary roots on the
/// authority, guards authority switches/disconnects, and refuses passing
/// client-local attachment paths to a remote CLI.
#[test]
fn terminal_session_creation_supports_remote_authorities_and_temporary_roots() {
    let source = crate::app::app_source();
    let source = source
        .split("\nmod tests {")
        .next()
        .expect("the module has production code");
    let terminal = source
        .split_once("    fn submit_new_terminal_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn submit_new_session("))
        .map(|(body, _)| body)
        .expect("the terminal submission should remain inspectable");
    assert!(
        terminal.contains("backend.workspace().ensure_temporary_session_root().await?"),
        "a temporary terminal session must ask the authority for its root"
    );
    assert!(
        terminal.contains("acquire_disconnect_guard()"),
        "in-flight remote terminal creation must keep the remote transport drained"
    );
    assert!(
        terminal.contains("if this.authority_generation != authority_generation {"),
        "switching authorities must drop stale terminal creation completions"
    );
    assert!(
        terminal.contains("if is_remote && !draft_attachments.is_empty() {"),
        "remote terminal creation must refuse client-local attachment paths"
    );
}

#[test]
fn sidebar_session_status_is_rendered_on_the_right_for_all_views() {
    let source = crate::app::app_source();
    let workspace_toggle = source
        .split_once("    fn activate_and_toggle_sidebar_workspace(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn set_sidebar_organization_drop_target_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("workspace toggle should remain inspectable");
    assert!(
        workspace_toggle
            .contains("let previous = self.ui_state.sidebar.collapsed_workspace_ids.clone();")
    );
    assert!(workspace_toggle.contains("let was_collapsed = previous.contains(&workspace_id);"));
    assert!(workspace_toggle.contains("if was_collapsed {"));
    assert!(workspace_toggle.contains("for (_, candidate) in &self.workspaces"));
    assert!(workspace_toggle.contains("candidate.project_id == project_id"));
    assert!(workspace_toggle.contains("collapsed_workspace_ids\n                        .insert"));

    let sidebar_session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_choice("))
        .map(|(body, _)| body)
        .expect("sidebar session renderer should remain inspectable");

    assert!(sidebar_session.contains("self.sidebar_session_row_state(session)"));
    assert!(source.contains("const SIDEBAR_SESSION_ROW_HEIGHT: f32 = 40.0;"));
    assert!(sidebar_session.contains(".h(px(SIDEBAR_SESSION_ROW_HEIGHT))"));
    assert!(sidebar_session.contains(".min_h(px(SIDEBAR_SESSION_ROW_HEIGHT))"));
    assert_eq!(
        sidebar_session
            .matches(".pl(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))")
            .count(),
        2,
        "normal and inline-rename rows should preserve the logo inset"
    );
    assert!(sidebar_session.contains(".top(px(8.0))"));
    assert!(sidebar_session.contains("sidebar_unselected_session_foreground("));
    assert!(sidebar_session.contains("cx.theme().sidebar_foreground,"));
    assert!(sidebar_session.contains(
        "sidebar_selected_session_background(cx.theme().sidebar_accent, cx.theme().is_dark())"
    ));
    assert!(sidebar_session.contains(".opacity(if selected { 1.0 } else { 0.90 })"));
    assert!(sidebar_session.contains(".group_hover(&hover_group, |style| style.opacity(1.0))"));
    assert!(sidebar_session.contains("sidebar_agent_logo(sidebar_agent_id.as_str(), true, cx)"));
    assert!(sidebar_session.contains(".when(selected, |this| this.font_semibold())"));
    assert!(sidebar_session.contains(".group_hover(&hover_group, |style| {"));
    assert!(sidebar_session.contains("style.text_color(cx.theme().sidebar_foreground)"));
    assert!(!sidebar_session.contains("selected, self.agent_turn_pending"));
    assert!(!sidebar_session.contains("let branch_path ="));
    assert!(!sidebar_session.contains(".when_some(branch_path"));
    assert!(
        sidebar_session
            .contains("let session_generating = display_state == AgentSessionState::Running")
    );
    assert!(sidebar_session.contains("sidebar-session-actions-{session_id_string}"));
    assert!(sidebar_session.contains(".group_hover(&hover_group, |style| style.visible())"));
    assert!(!sidebar_session.contains("Icon::new(IconName::LoaderCircle)"));
    assert!(!sidebar_session.contains("sidebar-session-error-{session_id_string}"));
    assert!(!sidebar_session.contains(".child(strings.sidebar_state_error)"));

    // The status column is not the row's own: the row hands the shared
    // builder its session's resolved state, and the builder paints every
    // row that lists one.
    assert!(sidebar_session.contains("SidebarSessionStatusColumn {"));
    assert!(sidebar_session.contains("prefix: \"sidebar-session\","));
    assert!(sidebar_session.contains("self.render_sidebar_status_column("));
    assert!(
        sidebar_session.contains("let scheduled_at_ms =")
            && sidebar_session.contains("self.scheduled_message_at_for_row(")
    );
    assert!(sidebar_session.contains(".child(status_column)"));
    assert!(sidebar_session.contains("icons/vibex/pin.svg"));
    assert!(sidebar_session.contains(".icon(if pinned {"));
    assert!(!sidebar_session.contains("sidebar_session_state_label("));
    assert!(!sidebar_session.contains("session_status_mark_for("));
    assert!(!sidebar_session.contains("sidebar_status_dot("));
    assert!(!sidebar_session.contains("format_sidebar_session_time("));

    // One column builder answers for every row: the mark, its label or
    // time, the marks that are not the session's state, and the yield to a
    // hover action cluster.
    let status_column = source
        .split_once("    fn render_sidebar_status_column(")
        .and_then(|(_, tail)| tail.split_once("\n    #[allow(clippy::too_many_arguments)]"))
        .map(|(body, _)| body)
        .expect("the session status column should remain inspectable");
    assert!(
        status_column
            .contains("let awaiting_user = display_state == AgentSessionState::NeedsInput")
    );
    assert!(status_column.contains("let generating = display_state == AgentSessionState::Running"));
    assert!(status_column.contains("let has_error = display_state == AgentSessionState::Error"));
    assert!(source.contains(".color(if auto_continue_enabled {"));
    assert!(source.contains("cx.theme().success"));
    // The column resolves its own state mark through the shared gate, which
    // owns the attention arm, the unread and failure exclusions, and the
    // rule that a settled session earns no mark.
    assert!(status_column.contains("let status_mark = if let Some(at_ms) = scheduled_at_ms {"));
    assert!(status_column.contains("sidebar_session_state_mark("));
    let gate = source
        .split_once("fn sidebar_session_state_mark(")
        .and_then(|(_, tail)| tail.split_once("\n/// Projects the state a sidebar row shows."))
        .map(|(body, _)| body)
        .expect("the shared state gate should remain inspectable");
    assert!(gate.contains("let has_error = display_state == AgentSessionState::Error"));
    assert!(gate.contains("sidebar_attention_icon("));
    assert!(gate.contains("needs_input_tooltip"));
    assert!(gate.contains("has_unread_completion"));
    assert!(gate.contains("display_state == AgentSessionState::Idle"));
    assert!(status_column.contains("!pinned && !awaiting_user && !generating"));
    assert!(status_column.contains("state_label.is_none()"));
    assert!(status_column.contains("|this| this.child(time_label)"));
    assert!(status_column.contains(".when_some(status_mark, |this, mark| this.child(mark))"));
    assert!(status_column.contains("this.group_hover(&hover_group, |style| style.invisible())"));
    assert!(status_column.contains("format!(\"{prefix}-status-{session_id}\")"));
    // Every mark the column mounts keeps an id scoped to the row that paints
    // it: the debug selector, the active-control container and icon marks,
    // the paused icon and the unread dot are the column's own, and the
    // attention and activity marks take theirs from the gate, which scopes
    // them by the same `prefix`.
    assert_eq!(
        status_column.matches("format!(\"{prefix}-").count(),
        5,
        "the column's own ids should all be scoped to the row that paints them"
    );
    assert_eq!(
        gate.matches("format!(\"{prefix}-").count(),
        2,
        "the gate's attention and activity ids should be scoped too"
    );
    // The pin mark owns the trailing slot of the status column: a pinned
    // session reports its own state in the lane to the mark's left, and the
    // unread and failure dots sit left of the pin too.
    let status_mark = status_column
        .find(".when_some(status_mark, |this, mark| this.child(mark))")
        .expect("the status column should draw the session state mark");
    let pin_mark = status_column
        .find(".when(pinned, |this| {")
        .expect("the status column should draw the pin mark");
    assert!(pin_mark > status_mark);
    assert!(status_column[pin_mark..].contains("icons/vibex/pin.svg"));
    assert!(status_column[..pin_mark].contains(".when(has_unread_completion, |this| {"));
    assert!(status_column[..pin_mark].contains(".when(has_error, |this| {"));
    assert!(status_column[..pin_mark].contains(".child(sidebar_status_dot(cx.theme().danger))"));
}

/// The running cue reaches the session title: a row whose Agent is
/// generating sweeps the shared timeline light across its title, and every
/// other row keeps a static title that asks for no animation frames.
#[test]
fn sidebar_running_session_titles_shimmer_with_the_shared_timeline_sweep() {
    let source = crate::app::app_source();
    let sidebar_session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_choice("))
        .map(|(body, _)| body)
        .expect("sidebar session renderer should remain inspectable");
    // Anchored on the gate, not on the line's wrapping: rustfmt reflows
    // this `if` between one and two lines depending on the condition.
    let title = sidebar_session
        .split_once("let row_title: AnyElement = if session_generating")
        .and_then(|(_, tail)| tail.split_once("\n        };\n"))
        .map(|(body, _)| body)
        .expect("the session title should keep its own running gate");

    assert!(title.contains("ShimmerText::new(row_title)"));
    assert!(title.contains("format!(\"sidebar-session-title-{session_id_string}\")"));
    assert!(title.contains("TIMELINE_SHIMMER_SWEEP"));
    assert!(title.contains("TIMELINE_SHIMMER_SPREAD"));
    // The sweep repeats for as long as it is mounted, so it takes the same
    // gate the row's status column uses for "the Agent is working" — a
    // parked, scheduled or idle row must not drive frames — and the
    // timeline's frame gate, so a late workbench stops every sweep at once.
    assert!(title.contains("row_title.into_any_element()"));
    assert!(
        sidebar_session
            .contains("let session_generating = display_state == AgentSessionState::Running")
    );
    assert_eq!(
        sidebar_session.matches(".child(row_title)").count(),
        1,
        "the title element is what the row's text column shows"
    );
}

#[test]
fn active_agent_turn_uses_the_stop_action_until_the_turn_finishes() {
    assert!(agent_turn_is_active(
        false,
        Some(AgentSessionState::Running)
    ));
    assert!(agent_turn_is_active(
        false,
        Some(AgentSessionState::NeedsInput)
    ));
    assert!(agent_turn_is_active(true, Some(AgentSessionState::Idle)));
    assert!(!agent_turn_is_active(false, Some(AgentSessionState::Idle)));
    assert!(!agent_turn_is_active(false, None));
}

#[test]
fn timeline_follow_resumes_only_after_scroll_is_idle_near_bottom() {
    assert_eq!(timeline_distance_to_bottom(-900.0, 1_000.0), 100.0);
    assert_eq!(timeline_distance_to_bottom(-1_010.0, 1_000.0), 0.0);
    assert!(timeline_should_resume_follow_after_scroll_idle(
        true,
        AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX,
        false,
    ));
    assert!(!timeline_should_resume_follow_after_scroll_idle(
        true,
        AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX + 1.0,
        false,
    ));
    assert!(!timeline_should_resume_follow_after_scroll_idle(
        true, 0.0, true
    ));
    // A short timeline can be within the near-bottom threshold even at its
    // top. Scrolling upward must preserve that explicit reading position.
    assert!(!timeline_should_resume_follow_after_scroll_idle(
        false,
        AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX / 2.0,
        false,
    ));
}

#[test]
fn sending_a_message_lands_the_timeline_on_the_new_turn() {
    let source = crate::app::app_source();

    // Every send path -- local, remote, native steer and the new-session
    // panel's first message -- installs the optimistic user message, so the
    // resume hangs off that install rather than one composer entry point.
    let install = source
        .split_once("    fn install_optimistic_user_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn discard_optimistic_user_message("))
        .map(|(body, _)| body)
        .expect("optimistic user message install should remain inspectable");
    let rebuild = install
        .find("self.rebuild_timeline_sizes();")
        .expect("the new turn should be sized before the scroll is asked for");
    let focus = install
        .find("self.focus_timeline_on_sent_message();")
        .expect("a sent message should move the timeline to its own turn");
    assert!(rebuild < focus);

    let focus = source
        .split_once("    fn focus_timeline_on_sent_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn apply_pending_timeline_scroll("))
        .map(|(body, _)| body)
        .expect("the sent-message scroll should remain inspectable");
    // The wheel-idle task carries the decision made before the send, and it
    // would restore that decision the moment it fires.
    let cancel_idle = focus
        .find("self.timeline_scroll_wheel_idle_task = None;")
        .expect("the pre-send wheel decision should be dropped");
    let clear_anchor = focus
        .find("self.timeline_scroll_anchor_pending = false;")
        .expect("a preserved anchor would fight the turn that was just sent");
    let follow = focus
        .find("self.timeline_follow.set_following_bottom(true);")
        .expect("sending resumes following the bottom");
    let request = focus
        .find("self.request_timeline_scroll_to_latest();")
        .expect("the resumed follow should ask for the bottom scroll");
    assert!(cancel_idle < clear_anchor && clear_anchor < follow && follow < request);
}

#[test]
fn timeline_bottom_control_uses_reveal_and_near_bottom_hysteresis() {
    assert!(!timeline_should_show_bottom_control(
        false, false, 500.0, false
    ));
    assert!(!timeline_should_show_bottom_control(
        true, true, 500.0, false
    ));
    assert!(!timeline_should_show_bottom_control(
        true,
        false,
        AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX,
        true,
    ));
    assert!(!timeline_should_show_bottom_control(
        true,
        false,
        AGENT_TIMELINE_BOTTOM_CONTROL_REVEAL_THRESHOLD_PX - 1.0,
        false,
    ));
    assert!(timeline_should_show_bottom_control(
        true,
        false,
        AGENT_TIMELINE_BOTTOM_CONTROL_REVEAL_THRESHOLD_PX,
        false,
    ));
    assert!(timeline_should_show_bottom_control(
        true,
        false,
        AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX + 1.0,
        true,
    ));
    assert!(!timeline_should_show_bottom_control(
        true,
        false,
        AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX,
        false,
    ));

    let source = crate::app::app_source();
    let workbench = source
        .split_once("    fn render_agent_workbench(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    assert!(workbench.contains("Icon::new(IconName::ArrowDown)"));
    assert!(workbench.contains("agent-timeline-bottom-control-open"));
    assert!(workbench.contains("agent-timeline-bottom-control-close"));
    assert!(workbench.contains(".fade(0.0, 1.0)"));
    assert!(workbench.contains(".fade(1.0, 0.0)"));
    assert!(!workbench.contains("icons/vibex/vibex-mark.svg"));
}

#[test]
fn timeline_scroll_wheel_repaints_follow_state_only_after_inertia_is_idle() {
    let source = crate::app::app_source();
    let handler = source
        .split_once("    fn handle_timeline_scroll_wheel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_timeline_scrollbar_interaction("))
        .map(|(body, _)| body)
        .expect("timeline wheel handler should remain inspectable");

    assert!(handler.contains("self.timeline_scroll.max_offset_for_scrollbar().y <= px(0.0)"));
    assert!(handler.contains(".timer(AGENT_TIMELINE_SCROLL_IDLE_DELAY)"));
    assert_eq!(
        handler
            .matches("this.notify_timeline_surfaces(cx);")
            .count(),
        1
    );
    assert_eq!(handler.matches("cx.notify();").count(), 0);

    // A wheel event reaches the pane under the pointer, not the focused one,
    // so the handler and the resume timer that follows it both run against
    // the session the pane shows. Clearing the borrowed view's follow state
    // instead left the scrolled pane following its own stream, which dragged
    // the reader back to the bottom on the next chunk.
    assert!(handler.contains("let session_id = self.view_session_id.clone();"));
    assert!(handler.contains("this.with_session_view_for_render(session_id.as_ref(),"));
    assert!(!handler.contains("session_generation"));

    let timeline = source
        .split_once("let timeline_render_session_id = self.timeline.session_id.clone();")
        .and_then(|(_, tail)| {
            tail.split_once("\n        let runtime_controls = self.render_runtime_controls(")
        })
        .map(|(body, _)| body)
        .expect("the timeline surface should remain inspectable");
    let wheel = timeline
        .find(".on_scroll({")
        .expect("the timeline should handle the wheel");
    let call = timeline[wheel..]
        .find("handle_timeline_wheel_bubble(")
        .expect("the wheel handler should route through the zero-write wheel bridge");
    assert!(call > 0);
}

#[test]
fn timeline_content_growth_preserves_explicit_follow_intent() {
    assert!(timeline_should_auto_follow_content(
        true, false, false, true
    ));
    assert!(!timeline_should_auto_follow_content(
        false, false, false, true,
    ));
    assert!(!timeline_should_auto_follow_content(
        true, true, false, true
    ));
    assert!(!timeline_should_auto_follow_content(
        true, false, true, true
    ));
    assert!(!timeline_should_auto_follow_content(
        true, false, false, false,
    ));
}

#[test]
fn append_only_streaming_measurements_do_not_shrink_the_turn() {
    assert_eq!(stable_streaming_timeline_height(None, 180.0, true), 180.0);
    assert_eq!(
        stable_streaming_timeline_height(Some(220.0), 180.0, true),
        220.0
    );
    assert_eq!(
        stable_streaming_timeline_height(Some(220.0), 260.0, true),
        260.0
    );
    assert_eq!(
        stable_streaming_timeline_height(Some(220.0), 180.0, false),
        180.0
    );
}

#[test]
fn streaming_measurements_shrink_when_the_rendered_layout_changes() {
    assert_eq!(
        stable_streaming_timeline_height_for_layout(Some(220.0), 180.0, true, Some(7), Some(7),),
        220.0
    );
    assert_eq!(
        stable_streaming_timeline_height_for_layout(Some(220.0), 180.0, true, Some(7), Some(8),),
        180.0
    );
    assert_eq!(
        stable_streaming_timeline_height_for_layout(Some(220.0), 180.0, true, None, Some(7),),
        180.0
    );
}

#[test]
fn transient_streaming_reparse_shrink_keeps_the_held_extent() {
    let now = Instant::now();
    // First shorter parse: hold the extent and queue the candidate.
    let (height, candidate) =
        settle_streaming_timeline_shrink(Some(220.0), 180.0, 220.0, true, None, now);
    assert_eq!(height, 220.0);
    let candidate = candidate.expect("an unsettled shrink stays queued");
    assert_eq!(candidate.confirmations, 1);
    assert!(!candidate.is_settled(now));

    // The parse catches up on the next paint: the candidate is dropped
    // instead of reclaiming the extent for a one-frame wobble.
    let (height, candidate) = settle_streaming_timeline_shrink(
        Some(220.0),
        220.0,
        220.0,
        true,
        Some(candidate),
        now + Duration::from_millis(16),
    );
    assert_eq!(height, 220.0);
    assert!(candidate.is_none());
}

#[test]
fn still_growing_streaming_content_never_settles_a_shrink() {
    let mut now = Instant::now();
    let mut candidate = None;
    // Each paint sees a different shorter document, so the window restarts
    // and the turn keeps the extent its streaming content already earned.
    for measured in [180.0, 196.0, 205.0, 212.0] {
        let (height, next) =
            settle_streaming_timeline_shrink(Some(220.0), measured, 220.0, true, candidate, now);
        assert_eq!(height, 220.0);
        candidate = Some(next.expect("a changing shrink never settles"));
        now += Duration::from_millis(200);
    }
    assert_eq!(candidate.expect("candidate").confirmations, 1);
}

#[test]
fn settled_streaming_shrink_reclaims_the_turn_extent() {
    let now = Instant::now();
    let observed = StreamingShrinkCandidate::observe(None, 180.0, now);
    let confirmed =
        StreamingShrinkCandidate::observe(Some(observed), 180.0, now + Duration::from_millis(120));
    assert_eq!(confirmed.confirmations, 2);
    // Repeat paints inside the settle window still hold the extent.
    assert!(!confirmed.is_settled(now + Duration::from_millis(120)));
    let (height, candidate) = settle_streaming_timeline_shrink(
        Some(220.0),
        180.0,
        220.0,
        true,
        Some(confirmed),
        now + Duration::from_millis(120),
    );
    assert_eq!(height, 220.0);
    assert!(candidate.is_some());

    // A settled candidate is real content reduction: reclaim it so
    // bottom-follow cannot park the viewport on stale slack.
    let (height, candidate) = settle_streaming_timeline_shrink(
        Some(220.0),
        180.0,
        220.0,
        true,
        Some(confirmed),
        now + AGENT_TIMELINE_STREAMING_SHRINK_SETTLE,
    );
    assert_eq!(height, 180.0);
    assert!(candidate.is_none());
}

#[test]
fn streaming_shrink_settling_needs_the_preserve_policy_and_an_extent() {
    let now = Instant::now();
    let queued = StreamingShrinkCandidate {
        height: 180.0,
        observed_at: now - AGENT_TIMELINE_STREAMING_SHRINK_SETTLE,
        confirmations: 8,
    };

    // A released preserve policy already owns the measured height.
    let (height, candidate) =
        settle_streaming_timeline_shrink(Some(220.0), 180.0, 180.0, false, Some(queued), now);
    assert_eq!(height, 180.0);
    assert!(candidate.is_none());

    // Nothing is held before the first measurement of the turn.
    let (height, candidate) =
        settle_streaming_timeline_shrink(None, 180.0, 180.0, true, Some(queued), now);
    assert_eq!(height, 180.0);
    assert!(candidate.is_none());

    // Growth keeps the larger extent and drops any shrink candidate.
    let (height, candidate) =
        settle_streaming_timeline_shrink(Some(220.0), 260.0, 260.0, true, Some(queued), now);
    assert_eq!(height, 260.0);
    assert!(candidate.is_none());

    // A sub-pixel difference is measurement noise, not a shrink.
    let (height, candidate) =
        settle_streaming_timeline_shrink(Some(220.0), 219.4, 220.0, true, Some(queued), now);
    assert_eq!(height, 220.0);
    assert!(candidate.is_none());
}

#[test]
fn streaming_shrink_reclaim_stays_wired_into_the_measurement_path() {
    let source = crate::app::app_source();
    let recorder = source
        .split_once("    fn record_timeline_turn_height(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Apply every height observed during the prior prepaint")
        })
        .map(|(body, _)| body)
        .expect("timeline height recorder should remain inspectable");
    assert!(recorder.contains("settle_streaming_timeline_shrink("));
    assert!(recorder.contains("self.timeline_streaming_shrink_candidates"));
    // A confirmed candidate must not be swallowed by the convergence
    // return: the settle window still needs its frames.
    assert!(recorder.contains("&& !shrink_awaiting_settle"));

    let invalidation = source
        .split_once("    fn invalidate_timeline_turn_measurement(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Height estimation walks every row body"))
        .map(|(body, _)| body)
        .expect("timeline turn invalidation should remain inspectable");
    assert!(invalidation.contains("self.timeline_streaming_shrink_candidates.remove(turn_id);"));

    let layout_invalidation = source
        .split_once("    fn invalidate_timeline_layout_measurements(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_timeline_layout_width("))
        .map(|(body, _)| body)
        .expect("timeline layout invalidation should remain inspectable");
    assert!(layout_invalidation.contains("self.timeline_streaming_shrink_candidates.clear();"));
}

#[test]
fn timeline_layout_width_cache_invalidates_only_for_real_changes() {
    assert!(timeline_layout_width_changed(None, Some(800.0)));
    assert!(!timeline_layout_width_changed(Some(800.0), Some(800.9)));
    assert!(timeline_layout_width_changed(Some(800.0), Some(801.0)));
    assert!(timeline_layout_width_changed(Some(800.0), None));

    let source = crate::app::app_source();
    let workbench = source
        .split_once("    fn render_agent_workbench(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    assert!(workbench.contains("sync_session_view_layout_width"));
    assert!(workbench.contains(".on_prepaint(move |bounds, _, cx|"));

    let invalidation = source
        .split_once("    fn invalidate_timeline_layout_measurements(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records the width a pane measured"))
        .map(|(body, _)| body)
        .expect("timeline layout invalidation should remain inspectable");
    assert!(invalidation.contains("self.timeline_row_sizes = Rc::new(Vec::new());"));

    // A pane's measured width belongs to the view that painted it, not to
    // whichever view happens to be borrowed when prepaint runs.
    let width_sync = source
        .split_once("    fn sync_session_view_layout_width(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_timeline_layout_width("))
        .map(|(body, _)| body)
        .expect("per-session width sync should remain inspectable");
    assert!(width_sync.contains(".session_views"));
    assert!(width_sync.contains("self.with_session_view(&session_id"));
    let prepaint = source
        .split_once("let timeline_layout_session_id = self.timeline.session_id.clone();")
        .map(|(_, tail)| tail)
        .expect("the prepaint closure should carry its session");
    assert!(
        prepaint.contains("this.sync_session_view_layout_width(session_id.as_ref(), width, cx);")
    );
}

/// A pane's measured *height* belongs to the view that painted it, exactly
/// like its width. Prepaint runs after the tree is built, so it parks the
/// measurement under its session and the pane's own render replays it.
/// Recording it against whichever view was borrowed made a split write every
/// pane's heights into one view, which failed the pending-height validation
/// and rebuilt the whole size table on every frame.
#[test]
fn timeline_turn_heights_are_routed_to_the_session_that_painted_them() {
    let source = crate::app::app_source();

    let defer = source
        .split_once("    fn defer_timeline_turn_height(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Replays the heights prepaint parked"))
        .map(|(body, _)| body)
        .expect("the deferred height recorder should remain inspectable");
    assert!(defer.contains("self.pending_timeline_turn_measurements"));
    assert!(defer.contains("self.record_timeline_turn_height("));

    // The replay only trusts a measurement whose turn still sits at the
    // index it was measured at.
    let flush = source
        .split_once("    fn flush_deferred_timeline_turn_heights(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Drops parked measurements for sessions"))
        .map(|(body, _)| body)
        .expect("the deferred height replay should remain inspectable");
    assert!(flush.contains(".remove(session_id.as_str())"));
    assert!(flush.contains("self.conversation_turns_cached();"));
    assert!(flush.contains("is_none_or(|turn| turn.id != turn_id)"));
    assert!(flush.contains("self.record_timeline_turn_height("));

    // Prepaint must carry the measured session instead of recording straight
    // into the borrowed view, and the render must replay before the extent is
    // validated.
    let prepaint = source
        .split_once("let timeline_measure_session_id: Option<SharedString>")
        .and_then(|(_, tail)| {
            tail.split_once("let runtime_controls = self.render_runtime_controls(")
        })
        .map(|(body, _)| body)
        .expect("the row prepaint closure should carry its session");
    assert!(prepaint.contains("this.defer_timeline_turn_height("));
    assert!(!prepaint.contains("this.record_timeline_turn_height("));

    let workbench = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("self.ensure_timeline_surface_view("))
        .map(|(body, _)| body)
        .expect("the workbench renderer should remain inspectable");
    let flush_call = workbench
        .find("self.flush_deferred_timeline_turn_heights(cx);")
        .expect("the renderer should replay parked heights");
    let apply_call = workbench
        .find("self.apply_pending_timeline_row_heights();")
        .expect("the renderer should apply the pending extent");
    assert!(flush_call < apply_call);

    // Dropping the layout drops the measurements taken against it.
    let invalidation = source
        .split_once("    fn invalidate_timeline_layout_measurements(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records the width a pane measured"))
        .map(|(body, _)| body)
        .expect("timeline layout invalidation should remain inspectable");
    assert!(invalidation.contains("self.invalidate_deferred_timeline_turn_heights();"));
}

#[test]
fn streaming_reasoning_measurements_match_timeline_and_live_rows() {
    let reasoning_row = TimelineRow {
        id: "reasoning:stream".into(),
        kind: TimelineRowKind::Reasoning,
        item_ids: vec!["item:stream".into()],
        turn_id: Some("turn:stream".into()),
        turn_item_count: 1,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: "Reasoning".into(),
        body: "Inspecting the workspace".into(),
        streaming: true,
        collapsible: true,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let turn = TimelineConversationTurn {
        id: "turn:stream".into(),
        user_row: None,
        subagent_rows: Default::default(),
        process_rows: vec![reasoning_row],
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: Some("Inspecting the workspace".into()),
        conclusion_row: None,
        runtime_attribution: None,
        complete: false,
        failed: false,
        pending_permission: false,
        item_count: 1,
        started_at_ms: 1,
        ended_at_ms: None,
        superseded: false,
    };

    let timeline_state = StreamingRowStateCache {
        turn_id: turn.id.clone(),
        row_id: "reasoning:stream".into(),
        body_len: "Inspecting the workspace".len(),
        body_chars: None,
    };
    assert_eq!(
        streaming_timeline_row_body_len(&turn, &timeline_state),
        Some(timeline_state.body_len)
    );

    let live_state = StreamingRowStateCache {
        turn_id: turn.id.clone(),
        row_id: "reasoning-live:turn:stream".into(),
        body_len: "Inspecting the workspace".len(),
        body_chars: None,
    };
    assert_eq!(
        streaming_timeline_row_body_len(&turn, &live_state),
        Some(live_state.body_len)
    );
}

#[test]
fn a_reasoning_window_caps_the_body_at_its_row_budget() {
    // A thought the window holds: the body is as tall as the thought.
    let short = reasoning_window_height("checking the parser", 80);
    assert!(short < REASONING_WINDOW_HEIGHT);

    // A thought it does not: the body is the cap, and nothing above the
    // window is charged for or drawn.
    let long = "reasoning row ".repeat(200);
    assert_eq!(reasoning_window_height(&long, 80), REASONING_WINDOW_HEIGHT);

    // The same body measured against a wider pane is still capped: the
    // window is a row count, so it is the wrapped line count that decides.
    assert_eq!(reasoning_window_height(&long, 400), REASONING_WINDOW_HEIGHT);
}

#[test]
fn only_a_streaming_body_opens_a_reasoning_window_and_the_choice_reshapes_rows() {
    let source = crate::app::app_source();

    // The policy: the window is for a body that is still arriving, and only
    // while the reader's choice asks for one.
    let policy = source
        .split_once("    fn reasoning_window(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_live_reasoning("))
        .map(|(body, _)| body)
        .expect("the window policy should remain inspectable");
    assert!(policy.contains("live_reasoning_uses_window(streaming)"));
    assert!(policy.contains("reasoning_window_height("));

    let rule = source
        .split_once("    fn live_reasoning_uses_window(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Flip a reasoning row between open and closed.")
        })
        .map(|(body, _)| body)
        .expect("the live window rule should remain inspectable");
    assert!(rule.contains("streaming"));
    assert!(rule.contains("ReasoningExpansionMode::Window"));

    // Nothing opens itself: the reader's own answer wins, and without one
    // the default-expansion preference decides for a settled thought and a
    // thought the Agent is still on alike.
    let open = source
        .split_once("    fn reasoning_row_open(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    /// Whether a thought that is still arriving is drawn in the fixed window.",
            )
        })
        .map(|(body, _)| body)
        .expect("the open rule should remain inspectable");
    assert!(open.contains("self.reasoning_expansion.get(row_id).copied()"));
    assert!(open.contains("reasoning_expanded_by_default"));
    assert!(!open.contains("live_reasoning_uses_window"));
    assert!(!open.contains("streaming"));

    // Both surfaces that draw a live body ask for the window, and the
    // timeline row asks with the row's own streaming flag rather than
    // assuming one.
    let row = source
        .split_once("    fn render_reasoning_row(")
        .and_then(|(_, tail)| {
            tail.split_once("\n        let summary = timeline_reasoning_summary_cached_at(")
        })
        .map(|(body, _)| body)
        .expect("the reasoning row renderer should remain inspectable");
    assert!(
        row.contains("let (remaining_source, hidden_body_bytes) =")
            && row.contains("self.reasoning_row_body_source(row, remaining_source)"),
        "a settled thought's body is folded before it is laid out"
    );
    assert!(
        row.contains("let arriving = self.row_is_arriving(row);")
            && row.contains(
                "let window = self.reasoning_window(arriving, remaining_source.as_deref());"
            ),
        "the window answers to the turn's liveness, not to a stale row flag"
    );
    assert!(row.contains("render_expanded_reasoning_layout("));

    let live = source
        .split_once("    fn render_live_reasoning(")
        .and_then(|(_, tail)| tail.split_once("\n        let sequence = i64::try_from("))
        .map(|(body, _)| body)
        .expect("the live reasoning renderer should remain inspectable");
    assert!(live.contains("let window = self.reasoning_window(true, remaining_source);"));

    // A window reshapes an expanded row from the whole thought to a fixed
    // box, so choosing the mode drops the measurements taken against the old
    // shape instead of repainting over them.
    let setter = source
        .split_once("    fn set_reasoning_expansion_mode(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_reasoning_expanded_by_default("))
        .map(|(body, _)| body)
        .expect("the expansion mode setter should remain inspectable");
    assert!(setter.contains("self.invalidate_timeline_layout_measurements();"));
    assert!(setter.contains("self.rebuild_timeline_sizes();"));
    assert!(setter.contains("self.queue_ui_state();"));

    // The mode is part of every fingerprint that decides whether a measured
    // turn is still the shape it was measured as.
    let shape_key = source
        .split_once("    fn timeline_turn_shape_key(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_layout_signature_uncached("))
        .map(|(body, _)| body)
        .expect("the turn shape key should remain inspectable");
    assert!(shape_key.contains(".reasoning_expansion_mode"));
    let signature = source
        .split_once("    fn timeline_turn_layout_signature_uncached(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Cheap fingerprint of every input"))
        .map(|(body, _)| body)
        .expect("the turn layout signature should remain inspectable");
    assert!(signature.contains(".reasoning_expansion_mode"));
    let estimate = source
        .split_once("    fn timeline_turn_estimate_signature(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Parks a turn height prepaint observed"))
        .map(|(body, _)| body)
        .expect("the estimate signature should remain inspectable");
    assert!(estimate.contains(".reasoning_expansion_mode"));
}

#[test]
fn active_turn_duration_uses_wall_clock_and_ticks_once_per_second() {
    assert_eq!(timeline_turn_duration_end(false, Some(12_345)), None);
    assert_eq!(timeline_turn_duration_end(true, Some(12_345)), Some(12_345));
    assert_eq!(AGENT_TURN_DURATION_TICK_INTERVAL, Duration::from_secs(1));

    let source = crate::app::app_source();
    let scheduler = source
        .split_once("    fn sync_timeline_duration_tick(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_timeline_scroll_to_latest("))
        .map(|(body, _)| body)
        .expect("timeline duration scheduler should remain inspectable");
    assert!(scheduler.contains(".timer(AGENT_TURN_DURATION_TICK_INTERVAL)"));
    assert!(scheduler.contains("this.timeline_duration_tick_task = None;"));
    assert!(scheduler.contains("this.notify_timeline_surface_views_only(cx);"));

    let workbench = source
        .split_once("    fn render_agent_workbench(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    assert!(workbench.contains("let turns_summary = self.conversation_turns_summary;"));
    assert!(
        workbench
            .contains("self.sync_timeline_duration_tick(turns_summary.has_incomplete_turn, cx);")
    );

    let turn_renderer = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("timeline turn renderer should remain inspectable");
    assert!(
        turn_renderer
            .contains("timeline_turn_duration_end(timeline_turn_finished(turn), turn.ended_at_ms)")
    );
    assert!(turn_renderer.contains("!timeline_turn_finished(turn)"));
}

#[test]
fn agent_generation_status_projects_phase_tools_and_token_rate() {
    let row = |id: &str, kind: TimelineRowKind, streaming: bool, body: &str| TimelineRow {
        id: id.to_string(),
        kind,
        item_ids: vec![id.to_string()],
        turn_id: Some("turn:generation".to_string()),
        turn_item_count: 0,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: kind == TimelineRowKind::AgentMessage,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: String::new(),
        body: body.to_string(),
        streaming,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let turn = |process_rows: Vec<TimelineRow>,
                conclusion_row: Option<TimelineRow>,
                live_status: Option<&str>,
                pending_permission: bool| TimelineConversationTurn {
        id: "turn:generation".to_string(),
        user_row: None,
        subagent_rows: Default::default(),
        process_rows,
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: live_status.map(str::to_string),
        conclusion_row,
        runtime_attribution: None,
        complete: false,
        failed: false,
        pending_permission,
        item_count: 0,
        started_at_ms: 1_000,
        ended_at_ms: None,
        superseded: false,
    };

    assert_eq!(
        agent_generation_phase(&turn(
            vec![row("tool", TimelineRowKind::ToolCall, true, "")],
            None,
            None,
            false,
        )),
        AgentGenerationPhase::CallingTool
    );
    assert_eq!(
        agent_generation_phase(&turn(
            vec![],
            Some(row("answer", TimelineRowKind::AgentMessage, true, "answer")),
            None,
            false,
        )),
        AgentGenerationPhase::Generating
    );
    assert_eq!(
        agent_generation_phase(&turn(vec![], None, Some("thinking"), false)),
        AgentGenerationPhase::Thinking
    );
    assert_eq!(
        agent_generation_phase(&turn(vec![], None, None, true)),
        AgentGenerationPhase::WaitingForApproval
    );
    assert_eq!(
        agent_generation_phase(&turn(vec![], None, None, false)),
        AgentGenerationPhase::Preparing
    );

    let activity_turn = turn(
        vec![
            row("tool", TimelineRowKind::ToolCall, false, ""),
            row("command", TimelineRowKind::Command, false, ""),
            row("reasoning", TimelineRowKind::Reasoning, true, ""),
        ],
        None,
        None,
        false,
    );
    assert_eq!(agent_generation_tool_call_count(&activity_turn), 2);

    let mut file_change_turn = turn(
        vec![
            row("file", TimelineRowKind::FileOperation, false, "edit"),
            row("thought", TimelineRowKind::Reasoning, true, "working"),
        ],
        None,
        Some("working"),
        false,
    );
    file_change_turn.process_rows[0].last_sequence = 7;
    file_change_turn.process_rows[1].last_sequence = 8;
    assert_eq!(
        timeline_turn_file_changes_cache_sequence(&file_change_turn),
        7
    );

    let compaction_turn = turn(
        vec![row(
            "reasoning",
            TimelineRowKind::Reasoning,
            true,
            "Working",
        )],
        None,
        None,
        false,
    );
    let compaction_session_id = VibexSessionId::parse("session_generation_compaction").unwrap();
    let compaction_items = vec![
        timeline_item_with_payload(
            &compaction_session_id,
            2,
            TimelineSource::Provider,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "*Context compacted".into(),
            }),
        ),
        timeline_item_with_payload(
            &compaction_session_id,
            3,
            TimelineSource::Provider,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "ACP agent switched to mode default".into(),
            }),
        ),
        timeline_item_with_payload(
            &compaction_session_id,
            4,
            TimelineSource::Provider,
            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message: "Context window compacted.".into(),
            }),
        ),
    ];
    assert_eq!(
        agent_generation_compaction_count(&compaction_turn, &compaction_items),
        2
    );

    let file_summary = TurnFileChangesSummary {
        files: vec![
            TurnFileChange {
                display_path: "src/lib.rs".into(),
                actionable_path: Some("src/lib.rs".into()),
                review_path: None,
                review_staged: false,
                added_lines: 8,
                removed_lines: 3,
                has_line_counts: true,
            },
            TurnFileChange {
                display_path: "src/main.rs".into(),
                actionable_path: Some("src/main.rs".into()),
                review_path: None,
                review_staged: false,
                added_lines: 2,
                removed_lines: 0,
                has_line_counts: true,
            },
        ],
    };
    assert_eq!(turn_file_changes_line_counts(&file_summary), Some((10, 3)));
    assert_eq!(
        turn_file_changes_line_counts(&TurnFileChangesSummary::default()),
        None
    );

    let output_turn = turn(
        vec![row("answer", TimelineRowKind::AgentMessage, true, "hello")],
        None,
        None,
        false,
    );
    assert_eq!(estimated_agent_output_tokens(&output_turn), Some(2));
    assert_eq!(
        agent_generation_output_tokens(&output_turn, Some(12), Some(10)),
        Some(2)
    );

    let reasoning_row_turn = turn(
        vec![row(
            "thought",
            TimelineRowKind::Reasoning,
            true,
            "thinking text",
        )],
        None,
        Some("thinking text"),
        false,
    );
    // Timeline mode: the reasoning body counts; the overlapping
    // live_status stream must not be double-counted.
    assert_eq!(
        estimated_agent_output_tokens(&reasoning_row_turn),
        Some(4) // ceil(13 / 4)
    );

    let completed_reasoning_with_live_status = turn(
        vec![row(
            "completed-thought",
            TimelineRowKind::Reasoning,
            false,
            "old",
        )],
        None,
        Some("new"),
        false,
    );
    assert_eq!(
        estimated_agent_output_tokens(&completed_reasoning_with_live_status),
        Some(2) // ceil(6 / 4)
    );

    let live_status_turn = turn(vec![], None, Some("thinking text"), false);
    // LatestAtBottom mode: the stream lives only in live_status.
    assert_eq!(estimated_agent_output_tokens(&live_status_turn), Some(4));
    assert_eq!(
        agent_generation_output_tokens(&live_status_turn, None, None),
        Some(4)
    );

    assert_eq!(
        agent_generation_token_rate(Some(10), Some(30), Duration::from_secs(2)),
        Some(10.0)
    );
    assert_eq!(
        agent_generation_token_rate(Some(30), Some(30), Duration::from_secs(2)),
        None
    );
    // A counter that went backwards is not a rate, and asking for one must
    // stay a `None`: the subtraction that would underflow while the guard
    // is false is exactly what aborted the app on a debug build.
    assert_eq!(
        agent_generation_token_rate(Some(30), Some(10), Duration::from_secs(2)),
        None
    );
    assert_eq!(
        agent_generation_token_rate(Some(30), Some(10), Duration::ZERO),
        None
    );
}

#[test]
fn timeline_height_measurements_are_batched_before_the_next_render() {
    let source = crate::app::app_source();
    let recorder = source
        .split_once("    fn record_timeline_turn_height(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Apply every height observed during the prior prepaint")
        })
        .map(|(body, _)| body)
        .expect("timeline height recorder should remain inspectable");
    assert!(recorder.contains("self.timeline_pending_turn_heights"));
    assert!(!recorder.contains("Rc::make_mut"));
    assert!(!recorder.contains("self.rebuild_timeline_sizes()"));

    let batch = source
        .split_once("    fn apply_pending_timeline_row_heights(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_distance_to_bottom("))
        .map(|(body, _)| body)
        .expect("timeline height batch should remain inspectable");
    assert_eq!(batch.matches("Rc::make_mut").count(), 1);

    let workbench = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    let apply = workbench
        .find("self.apply_pending_timeline_row_heights();")
        .expect("batched heights should be applied before rendering");
    let scroll = workbench
        .find("self.apply_pending_timeline_scroll();")
        .expect("pending bottom scroll should remain applied");
    assert!(apply < scroll);
    let rebuild = workbench
        .find("self.rebuild_timeline_sizes();")
        .expect("the virtual row table should be rebuilt before rendering");
    assert!(apply < rebuild && rebuild < scroll);
}

#[test]
fn restored_streaming_turn_retains_geometry_and_releases_the_shrink_guard() {
    let source = crate::app::app_source();

    let geometry = source
        .split_once("    fn refresh_borrowed_view_geometry(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Refetches one session's authoritative timeline")
        })
        .map(|(body, _)| body)
        .expect("view geometry refresh should remain inspectable");
    assert!(geometry.contains("self.timeline_measured_turn_layout_signatures.clear();"));
    assert!(geometry.contains("self.timeline_streaming_shrink_candidates.clear();"));
    assert!(!geometry.contains("self.invalidate_timeline_turn_measurement(&turn_id);"));
    assert!(geometry.contains("self.rebuild_timeline_sizes();"));

    let view_caches = source
        .split_once("    fn invalidate_render_caches(&mut self) {")
        .and_then(|(_, tail)| tail.split_once("\n    fn calculate_estimated_resident_bytes("))
        .map(|(body, _)| body)
        .expect("view render cache invalidation should remain inspectable");
    assert!(view_caches.contains("self.timeline_row_sizes = Rc::new(Vec::new());"));
}

#[test]
fn structured_timeline_cards_do_not_shrink_in_a_virtual_turn() {
    let source = crate::app::app_source();

    for (renderer, next_renderer) in [
        (
            "render_command_execution_card",
            "render_file_operation_card",
        ),
        (
            "render_file_operation_card",
            "render_agent_file_diff_preview",
        ),
        ("render_image_generation_card", "render_error_row"),
        (
            "render_permission_request_panel",
            "render_permission_response_actions",
        ),
    ] {
        let card = source
            .split_once(&format!("    fn {renderer}("))
            .and_then(|(_, tail)| tail.split_once(&format!("\n    fn {next_renderer}(")))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{renderer} should remain inspectable"));
        assert!(
            card.contains(".flex_none()"),
            "{renderer} must not shrink inside an estimated timeline turn"
        );
    }
}

#[test]
fn pending_command_permissions_render_as_one_blocked_command_card() {
    let source = crate::app::app_source();
    let process_rows = source
        .split_once("    fn timeline_process_units(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_process_run_layout("))
        .map(|(body, _)| body)
        .expect("timeline process unit walk should remain inspectable");
    assert!(process_rows.contains("Some(permission_row)"));
    assert!(process_rows.contains("row_index += 2"));

    let command_card = source
        .split_once("    fn render_command_execution_card(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_file_operation_card("))
        .map(|(body, _)| body)
        .expect("command renderer should remain inspectable");
    assert!(command_card.contains("permission_request_is_pending"));
    assert!(command_card.contains("agent_waiting_confirmation"));
    assert!(command_card.contains("!waiting_for_confirmation"));
    assert!(command_card.contains("render_permission_request_panel"));
    assert!(command_card.contains(".unwrap_or(false)"));
    assert!(!command_card.contains(".unwrap_or(command.status"));

    let image_card = source
        .split_once("    fn render_image_generation_card(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_error_row("))
        .map(|(body, _)| body)
        .expect("image renderer should remain inspectable");
    assert!(image_card.contains(".unwrap_or(false)"));
    assert!(!image_card.contains(".unwrap_or(in_progress || image.image_reference.is_some())"));

    let turn = source
        .split_once("    fn render_timeline_turn(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_turn_execution_attribution("))
        .map(|(body, _)| body)
        .expect("timeline turn renderer should remain inspectable");
    // The pending row is the surface that reads the runtime's live words
    // rather than deciding for itself, and it closes them with the mark of
    // work still arriving.
    assert!(turn.contains("agent_live_progress_text(turn, self.resolved_locale())"));
    assert!(turn.contains("agent_progress_label(&pending_text"));
    assert!(!turn.contains("agent_generation_status_label"));
    assert!(!turn.contains("if turn.pending_permission"));

    let surface = source
        .split_once("fn agent_live_progress_text(")
        .and_then(|(_, tail)| tail.split_once("\nfn agent_generation_tool_call_count("))
        .map(|(body, _)| body)
        .expect("the live projections should remain inspectable");
    let (progress, bar_label) = surface
        .split_once("fn agent_generation_status_label(")
        .expect("the bar's fixed projection should remain inspectable");

    assert!(progress.contains("if turn.pending_permission"));
    assert!(progress.contains("agent_waiting_confirmation"));
    assert!(progress.contains("turn.live_status"));
    assert!(
        progress.contains("agent_generation_phase_label(agent_generation_phase(turn), locale)")
    );
    assert_eq!(
        locale::strings(locale::ResolvedLocale::ZhCn).agent_waiting_confirmation,
        "等待确认中..."
    );

    // The bar over the composer is the phase surface: it names one of the
    // fixed words and never the runtime's own line, which carries the
    // model's half-written reasoning while it thinks.
    assert!(!bar_label.contains("turn.live_status"));
    assert!(bar_label.contains("if turn.pending_permission"));
    assert!(bar_label.contains("agent_waiting_confirmation"));
    assert!(
        bar_label.contains("agent_generation_phase_label(agent_generation_phase(turn), locale)")
    );

    let bar = source
        .split_once("    fn render_agent_generation_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn agent_token_usage_metrics("))
        .map(|(body, _)| body)
        .expect("the generation status renderer should remain inspectable");
    assert!(
        bar.contains("agent_generation_status_label(&turn, locale)"),
        "the information bar opens with the fixed phase word"
    );
    assert!(!bar.contains("agent_live_progress_text"));
    assert!(!bar.contains("agent_pending_response"));

    let table = source
        .split_once("fn agent_generation_phase_label(")
        .and_then(|(_, tail)| tail.split_once("\n/// The words a running turn does its work in"))
        .map(|(body, _)| body)
        .expect("the phase vocabulary should remain inspectable");
    assert!(
        !table.contains("..."),
        "the shared phase table must not carry the row's mark"
    );
}

#[test]
fn permission_alert_jumps_to_its_card_and_dismissal_refreshes_the_session_state() {
    let source = crate::app::app_source();
    let alert = source
        .split_once("// Tauri parity: \"Permission waiting for review\" alert above the timeline.")
        .and_then(|(_, tail)| tail.split_once(".child(timeline_surface)"))
        .map(|(body, _)| body)
        .expect("permission alert should remain inspectable");
    // The alert is both the jump affordance and the dismissal control, so
    // closing it must not run the body's own click handler.
    assert!(alert.contains("this.reveal_pending_permission_card(cx)"));
    assert!(alert.contains("Button::new(\"permission-alert-dismiss\")"));
    assert!(alert.contains("cx.stop_propagation();"));
    assert!(alert.contains("this.dismiss_pending_permission_alert("));

    let reveal = source
        .split_once("    fn reveal_pending_permission_card(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// The newest pending request the alert covers")
        })
        .map(|(body, _)| body)
        .expect("permission reveal should remain inspectable");
    // The list only scrolls whole rows, so the card is revealed once its
    // row has been laid out.
    assert!(reveal.contains("self.pending_permission_reveal_item_id = Some(target.item_id);"));
    assert!(reveal.contains("self.timeline_scroll"));
    assert!(reveal.contains("scroll_to_reveal_item"));

    let dismiss = source
        .split_once("    fn dismiss_pending_permission_alert(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether the alert stays hidden"))
        .map(|(body, _)| body)
        .expect("permission dismissal should remain inspectable");
    // Closing only puts the alert away: the sidebar is refreshed against
    // the session's latest state instead of being told the request is gone.
    assert!(dismiss.contains("self.load_agent_overview(cx);"));
    assert!(dismiss.contains("self.refresh_selected_agent_timeline(cx);"));
    assert!(!dismiss.contains("pending_user_request_ids"));
    // The dismissal rides the persisted UI state, so a restart does not
    // bring the alert back.
    assert!(dismiss.contains("dismissed_permission_alerts"));
    assert!(dismiss.contains("self.queue_ui_state();"));

    // The banner is shown only while the request is still answerable, and
    // the check reads the same signature the dismissal records.
    let banner = source
        .split_once("        let pending_permission = turns_summary.has_pending_permission")
        .map(|(_, tail)| tail)
        .and_then(|tail| tail.split_once(";\n"))
        .map(|(body, _)| body)
        .expect("the banner condition should remain inspectable");
    assert!(banner.contains("self.permission_alert_is_pending(live_session_id.as_ref())"));

    // A dismissal only holds while the same requests are pending, so the
    // next request shows the alert again.
    let dismissed = source
        .split_once("    fn permission_alert_is_dismissed(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether the permission alert belongs"))
        .map(|(body, _)| body)
        .expect("alert dismissal state should remain inspectable");
    assert!(dismissed.contains("dismissed_permission_alerts"));
    assert!(dismissed.contains("pending_permission_alert_signature"));

    // Closing the banner must be a real dismissal: the alert only owns
    // requests the session can still be parked on, so a click that hides it
    // leaves nothing pending to bring it back on the next frame.
    let answerable = source
        .split_once("    fn permission_alert_is_pending(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The pending-request set"))
        .map(|(body, _)| body)
        .expect("the alert's answerability should remain inspectable");
    assert!(answerable.contains("self.pending_permission_alert_signature()"));
    assert!(answerable.contains("self.permission_alert_is_dismissed(Some(session_id))"));
    assert!(answerable.contains("session_awaits_user_input("));
    assert!(answerable.contains("session.display_state()"));
}

/// A raw input the runtime cut at its size limit no longer parses. It is
/// not a command, so it is not shown as the card's action, and next to a
/// diff it is dropped as the same change again.
#[test]
fn a_truncated_raw_input_is_not_the_cards_action() {
    let mut request = vibex_core::PermissionRequest {
        id: RequestId::new(),
        session_id: VibexSessionId::parse("session_permission_truncated").unwrap(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: vibex_core::PermissionRiskCategory::FileWrite,
        title: "Write `big.txt`".into(),
        details: vec![vibex_core::PermissionActionDetail {
            label: "input".into(),
            value: format!(
                "{{\"file_path\":\"big.txt\",\"content\":\"{}...(truncated)",
                "x".repeat(64)
            ),
        }],
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: Vec::new(),
        status: vibex_core::PermissionRequestStatus::Pending,
        requested_at_ms: 1,
        expires_at_ms: None,
    };
    let projection = permission_card_projection(&request);
    assert_eq!(projection.action, None);
    assert_eq!(projection.details.len(), 1);
    assert_eq!(projection.details[0].0, "input");

    request.details.push(vibex_core::PermissionActionDetail {
        label: "diff".into(),
        value: "--- big.txt\n+++ big.txt\n@@ -0,0 +1,1 @@\n+xxxx\n".into(),
    });
    let projection = permission_card_projection(&request);
    assert_eq!(projection.action, None);
    assert!(projection.details.is_empty(), "{:?}", projection.details);
    assert!(projection.diff.is_some());
}

/// Only a `--- `/`+++ ` pair is a file header: a removed `-- comment`
/// or an added `++i` is a change.
#[test]
fn permission_diff_headers_are_told_from_changed_lines() {
    let diff = "--- a.sql\n+++ a.sql\n@@ -1,2 +1,2 @@\n--- old comment\n+++i;\n context";
    assert_eq!(
        permission_diff_lines(diff)
            .into_iter()
            .map(|(_, kind)| kind)
            .collect::<Vec<_>>(),
        vec![
            PermissionDiffLine::Header,
            PermissionDiffLine::Header,
            PermissionDiffLine::Hunk,
            PermissionDiffLine::Removed,
            PermissionDiffLine::Added,
            PermissionDiffLine::Context,
        ]
    );
}

/// `Y` and `N` answer only an option they name exactly.
#[test]
fn a_bare_key_answers_only_the_option_it_names() {
    let option = |id: &str, response| vibex_core::PermissionResponseOption {
        option_id: id.to_string(),
        label: id.to_string(),
        response,
    };
    // Claude's plan approval, with the option ids `claude-agent-acp` sends.
    let plan = vec![
        option(
            "exit-plan-bypass",
            PermissionResponseKind::AlwaysAllowForSession,
        ),
        option(
            "exit-plan-auto",
            PermissionResponseKind::AlwaysAllowForSession,
        ),
        option("exit-plan-default", PermissionResponseKind::Approve),
        option("reject", PermissionResponseKind::Deny),
    ];
    assert_eq!(
        bare_key_permission_option(&plan, PermissionResponseKind::Approve),
        Some(Some("exit-plan-default".to_string()))
    );
    assert_eq!(
        bare_key_permission_option(&plan, PermissionResponseKind::Deny),
        Some(Some("reject".to_string()))
    );
    let two_approves = vec![
        option("once", PermissionResponseKind::Approve),
        option("once-here", PermissionResponseKind::Approve),
        option("no", PermissionResponseKind::Deny),
        option("never", PermissionResponseKind::Deny),
    ];
    assert_eq!(
        bare_key_permission_option(&two_approves, PermissionResponseKind::Approve),
        None,
        "Y cannot say which approve was meant"
    );
    assert_eq!(
        bare_key_permission_option(&two_approves, PermissionResponseKind::Deny),
        Some(None),
        "N leaves the narrowest refusal to the runtime"
    );
    let always_only = vec![
        option("always", PermissionResponseKind::AlwaysAllowForSession),
        option("no", PermissionResponseKind::Deny),
    ];
    assert_eq!(
        bare_key_permission_option(&always_only, PermissionResponseKind::Approve),
        None,
        "Y never becomes an always-allow"
    );
    assert_eq!(
        bare_key_permission_option(&[], PermissionResponseKind::Approve),
        Some(None)
    );
}

#[test]
fn permission_projection_carries_an_edit_diff_apart_from_the_details() {
    let request = vibex_core::PermissionRequest {
        id: RequestId::new(),
        session_id: VibexSessionId::parse("session_permission_diff").unwrap(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: vibex_core::PermissionRiskCategory::FileWrite,
        title: "Edit `src/lib.rs`".into(),
        details: vec![vibex_core::PermissionActionDetail {
            label: "diff".into(),
            value: "--- src/lib.rs\n+++ src/lib.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn b() {}\n".into(),
        }],
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: Vec::new(),
        status: vibex_core::PermissionRequestStatus::Pending,
        requested_at_ms: 1,
        expires_at_ms: None,
    };
    let projection = permission_card_projection(&request);
    assert!(projection.diff.as_deref().unwrap().contains("+fn b() {}"));
    assert!(projection.details.is_empty());
}

#[test]
fn permission_projection_keeps_action_context_and_hides_transport_metadata() {
    let request = vibex_core::PermissionRequest {
        id: RequestId::new(),
        session_id: VibexSessionId::parse("session_permission_projection").unwrap(),
        project_id: None,
        workspace_id: None,
        provider_request_id: Some("provider-request-7".into()),
        risk_category: vibex_core::PermissionRiskCategory::Command,
        title: "execute".into(),
        details: vec![
            vibex_core::PermissionActionDetail {
                label: "tool".into(),
                value: "terminal".into(),
            },
            vibex_core::PermissionActionDetail {
                label: "toolCallId".into(),
                value: "tool-call-7".into(),
            },
            vibex_core::PermissionActionDetail {
                label: "requestId".into(),
                value: "request-7".into(),
            },
            vibex_core::PermissionActionDetail {
                label: "input".into(),
                value: serde_json::json!({
                    "cmd": "date '+ACP permission preview'",
                    "workdir": "/repo"
                })
                .to_string(),
            },
            vibex_core::PermissionActionDetail {
                label: "options".into(),
                value: "allow_once,reject_once".into(),
            },
            vibex_core::PermissionActionDetail {
                label: "optionKinds".into(),
                value: "allow_once,reject_once".into(),
            },
        ],
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: Vec::new(),
        status: vibex_core::PermissionRequestStatus::Pending,
        requested_at_ms: 1,
        expires_at_ms: None,
    };

    let projection = permission_card_projection(&request);
    assert_eq!(
        projection.action.as_deref(),
        Some("date '+ACP permission preview'")
    );
    assert_eq!(projection.details, vec![("cwd".into(), "/repo".into())]);
    let projection_debug = format!("{projection:?}");
    for internal_value in [
        "terminal",
        "tool-call-7",
        "request-7",
        "allow_once",
        "provider-request-7",
    ] {
        assert!(!projection_debug.contains(internal_value));
    }
}

#[test]
fn settled_elicitation_rows_keep_the_question_and_the_recorded_answers() {
    let request = ElicitationRequest {
        id: RequestId::new(),
        session_id: VibexSessionId::parse("session_elicitation_summary").unwrap(),
        provider_request_id: None,
        tool_call_id: None,
        message: "Which state model should the right rail use?".into(),
        title: Some("Right rail state".into()),
        description: None,
        fields: vec![
            ElicitationField {
                id: "approach".into(),
                title: "Approach".into(),
                description: None,
                required: true,
                kind: ElicitationFieldKind::Text {
                    min_length: None,
                    max_length: None,
                    pattern: None,
                    format: None,
                    default: None,
                    options: vec![
                        vibex_core::ElicitationOption {
                            value: "global".into(),
                            title: "Global GPUI state".into(),
                            description: None,
                        },
                        vibex_core::ElicitationOption {
                            value: "local".into(),
                            title: "Local entity state".into(),
                            description: None,
                        },
                    ],
                },
            },
            ElicitationField {
                id: "notes".into(),
                title: "Notes".into(),
                description: None,
                required: false,
                kind: ElicitationFieldKind::Text {
                    min_length: None,
                    max_length: None,
                    pattern: None,
                    format: None,
                    default: None,
                    options: Vec::new(),
                },
            },
        ],
        status: vibex_core::ElicitationRequestStatus::Accepted,
        requested_at_ms: 1,
    };
    let resolution = vibex_core::ElicitationResolution {
        request_id: request.id.clone(),
        session_id: request.session_id.clone(),
        action: ElicitationResolutionAction::Accept,
        answers: std::collections::BTreeMap::from([
            (
                "approach".into(),
                vibex_core::ElicitationAnswerValue::String("global".into()),
            ),
            (
                "notes".into(),
                vibex_core::ElicitationAnswerValue::String("Keep the row compact".into()),
            ),
        ]),
        responder_device_id: None,
        resolved_at_ms: 2,
    };

    let answers = elicitation_answer_summaries(&request, Some(&resolution));
    assert_eq!(answers.len(), 2);
    // Option values resolve to the label the form actually showed.
    assert_eq!(answers[0].value, "Global GPUI state");
    assert_eq!(answers[0].choices, vec!["Global GPUI state".to_string()]);
    assert_eq!(answers[1].value, "Keep the row compact");
    assert!(answers[1].choices.is_empty());
    assert_eq!(
        elicitation_answer_preview_text(&answers),
        "Approach: Global GPUI state · Notes: Keep the row compact"
    );
    assert_eq!(
        elicitation_resolution_status(&request, Some(&resolution)),
        (
            Some(ElicitationResolutionAction::Accept),
            elicitation_resolution_action_label(ElicitationResolutionAction::Accept)
        )
    );

    // A declined request records no answers, so the row must say so rather
    // than paint an empty answer list.
    let declined = vibex_core::ElicitationResolution {
        action: ElicitationResolutionAction::Decline,
        answers: std::collections::BTreeMap::new(),
        ..resolution
    };
    assert!(elicitation_answer_summaries(&request, Some(&declined)).is_empty());
    assert_eq!(
        elicitation_resolution_status(&request, Some(&declined)).0,
        Some(ElicitationResolutionAction::Decline)
    );
    assert!(elicitation_answer_summaries(&request, None).is_empty());
}

/// A half-filled elicitation belongs to the session that asked for it.
///
/// Switching sessions swaps the borrowed timeline. The options the user
/// picked and the text they typed are an answer they have not sent yet, so
/// they must still be there when the session comes back; only a resolution
/// for the request, or the session going away, may clear the form.
#[gpui::test]
fn elicitation_forms_outlive_the_session_view_that_painted_them(cx: &mut TestAppContext) {
    struct ElicitationFormProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for ElicitationFormProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        ElicitationFormProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());

    let session = |session_id: &str| AgentSession {
        id: VibexSessionId::parse(session_id).expect("session id"),
        title: session_id.into(),
        project_id: ProjectId::new(),
        workspace_id: WorkspaceId::new(),
        workspace_root: "/tmp/vibex-elicitation-form".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 2,
        last_message_at_ms: 2,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };
    let session_id = VibexSessionId::parse("session_elicitation_form_a").expect("session id");
    let other_session_id = VibexSessionId::parse("session_elicitation_form_b").expect("session id");
    let request = ElicitationRequest {
        id: RequestId::new(),
        session_id: session_id.clone(),
        provider_request_id: None,
        tool_call_id: None,
        message: "Which state model should the right rail use?".into(),
        title: None,
        description: None,
        fields: vec![
            ElicitationField {
                id: "approach".into(),
                title: "Approach".into(),
                description: None,
                required: false,
                kind: ElicitationFieldKind::Text {
                    min_length: None,
                    max_length: None,
                    pattern: None,
                    format: None,
                    default: None,
                    options: vec![vibex_core::ElicitationOption {
                        value: "global".into(),
                        title: "Global GPUI state".into(),
                        description: None,
                    }],
                },
            },
            ElicitationField {
                id: "notes".into(),
                title: "Notes".into(),
                description: None,
                required: false,
                kind: ElicitationFieldKind::Text {
                    min_length: None,
                    max_length: None,
                    pattern: None,
                    format: None,
                    default: None,
                    options: Vec::new(),
                },
            },
        ],
        status: vibex_core::ElicitationRequestStatus::Pending,
        requested_at_ms: 1,
    };
    let notes_key = VibexWorkbench::elicitation_input_key(request.id.as_str(), "notes");

    workbench.update_in(cx, |workbench, window, cx| {
        workbench
            .sessions
            .push(session("session_elicitation_form_a"));
        workbench
            .sessions
            .push(session("session_elicitation_form_b"));
        workbench.timeline.replace_authoritative(
            session_id.clone(),
            [timeline_item_with_payload(
                &session_id,
                1,
                TimelineSource::Provider,
                TimelinePayload::ElicitationRequest(request.clone()),
            )],
        );
        workbench.ensure_elicitation_form(&request, window, cx);
        workbench
            .elicitation
            .drafts
            .get_mut(request.id.as_str())
            .expect("draft")
            .select_option("approach", "global");
        let notes = workbench
            .elicitation
            .inputs
            .get(&notes_key)
            .cloned()
            .expect("text field input");
        notes.update(cx, |notes, cx| {
            notes.set_value("the rail stays compact", window, cx)
        });

        // Borrowing another session's timeline is what a switch leaves
        // behind; the form must not be mistaken for a vanished request.
        workbench
            .timeline
            .replace_authoritative(other_session_id.clone(), std::iter::empty::<TimelineItem>());
        workbench.prune_elicitation_forms(cx);
        let draft = workbench
            .elicitation
            .drafts
            .get(request.id.as_str())
            .expect("a pending form survives the view that painted it");
        assert_eq!(draft.text("approach"), Some("global"));
        assert_eq!(
            draft.text("notes"),
            Some("the rail stays compact"),
            "typing is mirrored into the draft that outlives the textarea"
        );
        assert!(workbench.elicitation.inputs.contains_key(&notes_key));

        // A resolution seen in the request's own timeline settles it.
        workbench.timeline.replace_authoritative(
            session_id.clone(),
            [
                timeline_item_with_payload(
                    &session_id,
                    1,
                    TimelineSource::Provider,
                    TimelinePayload::ElicitationRequest(request.clone()),
                ),
                timeline_item_with_payload(
                    &session_id,
                    2,
                    TimelineSource::User,
                    TimelinePayload::ElicitationResolution(vibex_core::ElicitationResolution {
                        request_id: request.id.clone(),
                        session_id: session_id.clone(),
                        action: ElicitationResolutionAction::Accept,
                        answers: BTreeMap::new(),
                        responder_device_id: None,
                        resolved_at_ms: 2,
                    }),
                ),
            ],
        );
        workbench.prune_elicitation_forms(cx);
        assert!(
            !workbench
                .elicitation
                .drafts
                .contains_key(request.id.as_str())
        );
        assert!(!workbench.elicitation.inputs.contains_key(&notes_key));

        // A form of a session that has gone away goes with it.
        workbench.ensure_elicitation_form(&request, window, cx);
        assert!(
            workbench
                .elicitation
                .drafts
                .contains_key(request.id.as_str())
        );
        workbench
            .sessions
            .retain(|session| session.id != session_id);
        workbench.prune_elicitation_forms(cx);
        assert!(
            !workbench
                .elicitation
                .drafts
                .contains_key(request.id.as_str())
        );
    });
}

#[test]
fn turn_stall_notice_waits_for_ten_silent_minutes() {
    let now_ms = 1_700_000_000_000_i64;
    let timeout_ms = AGENT_TURN_STALL_TIMEOUT.as_millis() as i64;
    assert_eq!(AGENT_TURN_STALL_TIMEOUT, Duration::from_secs(10 * 60));

    // Output a minute ago is a turn that is working, whatever its age.
    assert!(!turn_stall_notice_is_due(
        true,
        now_ms - 60_000,
        false,
        now_ms
    ));
    assert!(!turn_stall_notice_is_due(
        true,
        now_ms - (timeout_ms - 1_000),
        false,
        now_ms
    ));
    // The threshold itself is the first frame that asks.
    assert!(turn_stall_notice_is_due(
        true,
        now_ms - timeout_ms,
        false,
        now_ms
    ));
    // A turn that ended, or that the reader already answered, is quiet.
    assert!(!turn_stall_notice_is_due(
        false,
        now_ms - timeout_ms,
        false,
        now_ms
    ));
    assert!(!turn_stall_notice_is_due(
        true,
        now_ms - timeout_ms,
        true,
        now_ms
    ));
    // A clock that ran ahead of the wall clock is not a stall.
    assert!(!turn_stall_notice_is_due(
        true,
        now_ms + 5_000,
        false,
        now_ms
    ));
}

#[test]
fn turn_stall_notice_names_the_silence_in_the_reader_language() {
    assert_eq!(
        turn_stall_notice_label(locale::ResolvedLocale::ZhCn, "12m 3s"),
        "任务已 12m 3s 没有任何输出，是否终止后继续任务？"
    );
    assert_eq!(
        turn_stall_notice_label(locale::ResolvedLocale::ZhTw, "12m 3s"),
        "任務已 12m 3s 沒有輸出，是否終止後繼續任務？"
    );
    assert_eq!(
        turn_stall_notice_label(locale::ResolvedLocale::En, "12m 3s"),
        "No output for 12m 3s. Stop the turn and continue?"
    );
}

#[test]
fn the_stall_notice_rides_above_the_composer_input() {
    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");

    let notice_position = composer
        .find(".when_some(turn_stall_notice")
        .expect("the composer should render the turn stall notice");
    let input_position = composer
        .find(".h(px(composer_surface_height_now))")
        .expect("the composer surface should remain the input box");
    assert!(
        notice_position < input_position,
        "the notice belongs above the input box, not inside it"
    );
    assert!(
        composer.contains("|| turn_stall_notice.is_some()"),
        "a notice row asks for the full composer box"
    );
    // The two answers the notice offers are the whole interaction.
    let notice = source
        .split_once("    fn render_turn_stall_notice(")
        .and_then(|(_, tail)| tail.split_once("\n    fn terminate_stalled_turn_and_continue("))
        .map(|(body, _)| body)
        .expect("stall notice renderer should remain inspectable");
    assert!(notice.contains("Button::new(\"turn-stall-terminate\")"));
    assert!(notice.contains("Button::new(\"turn-stall-dismiss\")"));
    assert!(notice.contains("turn_stall_notice_label("));
    assert!(notice.contains("dismiss_turn_stall_watch("));
}

#[test]
fn stopping_a_stalled_turn_interrupts_before_continuing() {
    let source = crate::app::app_source();
    let action = source
        .split_once("    fn terminate_stalled_turn_and_continue(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Draws the failover prompt"))
        .map(|(body, _)| body)
        .expect("the stall action should remain inspectable");

    // The two halves are ordered: a continuation that raced the old turn
    // would be rejected as a turn already in flight.
    let interrupt = action
        .find(".interrupt(MutationRequest::new(session_id.clone()))")
        .expect("the stalled turn has to be interrupted");
    let continue_turn = action
        .find(".continue_turn(")
        .expect("the interrupted turn has to be continued");
    assert!(interrupt < continue_turn);
    assert!(action.contains("session.state != AgentSessionState::Running =>"));
    assert!(action.contains("break;"));
    assert!(action.contains("ContinueAgentTurnRequest"));
}

#[test]
fn agent_errors_render_above_the_composer_instead_of_the_page_header() {
    let source = crate::app::app_source();
    let workbench = source
        .split_once("    fn render_agent_workbench(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");

    assert!(!workbench.contains(".when_some(self.agent_error.clone()"));
    assert!(composer.contains("let session_state = self.live_agent_session_state();"));
    assert!(!composer.contains("self.view_session().map(|session| session.state)"));
    let error_position = composer
        .find(".when_some(self.agent_error.clone()")
        .expect("composer should render Agent errors");
    let interrupted_position = composer
        .find(".when(continuation_available")
        .expect("composer should keep the interrupted-turn continuation row");
    assert!(error_position < interrupted_position);
}

#[test]
fn phone_control_strip_renders_above_composer_not_timeline_top() {
    let source = crate::app::app_source();
    let workbench = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    let strip = source
        .split_once("    fn render_active_phone_control_strip(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_disclosure_progress("))
        .map(|(body, _)| body)
        .expect("phone control strip renderer should remain inspectable");

    assert!(
        !workbench.contains("render_active_phone_control_strip"),
        "phone control strip should live docked above the composer input, not above the timeline"
    );
    let generation_pos = composer
        .find(".when_some(generation_status")
        .expect("composer should render generation status above the extension tray");
    let queue_pos = composer
        .find(".when_some(composer_queue, |this, queue|")
        .expect("composer should render the queued-message tray");
    let goal_pos = composer
        .find(".when_some(composer_goal, |this, goal|")
        .expect("composer should render the active goal tray");
    let phone_pos = composer
        .find(".when_some(phone_control_strip, |this, strip|")
        .expect("composer should render the active phone control strip");
    let surface_pos = composer
        .find(".h(px(composer_surface_height_now))")
        .expect("composer input surface should follow its docked extension tray");
    assert!(generation_pos < queue_pos);
    assert!(queue_pos < goal_pos);
    assert!(goal_pos < phone_pos);
    assert!(phone_pos < surface_pos);
    assert!(
        composer.contains("|| phone_control_strip.is_some()"),
        "phone control strip should enable the composer seam shadow like the queue tray"
    );
    let phone_mount = &composer[phone_pos..surface_pos];
    assert!(
        phone_mount.contains(".px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))"),
        "phone control strip should share the queue tray's horizontal inset"
    );
    assert!(
        !phone_mount.contains(".pb_2()"),
        "phone control strip should dock flush against the composer input without a bottom gap"
    );
    assert!(strip.contains(".rounded_tl(px(COMPOSER_SURFACE_RADIUS))"));
    assert!(strip.contains(".rounded_tr(px(COMPOSER_SURFACE_RADIUS))"));
    assert!(strip.contains(".border_b_0()"));
    assert!(strip.contains(".bg(composer_queue_surface_background("));
}

#[test]
fn bot_custody_strip_renders_above_composer_not_timeline_top() {
    let source = crate::app::app_source();
    let bot_wiring = include_str!("../../bot_wiring.rs");
    let workbench = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    let strip = bot_wiring
        .split_once("    pub(super) fn render_bot_session_custody_strip(")
        .map(|(_, tail)| tail)
        .expect("bot custody strip renderer should remain inspectable");

    assert!(
        !workbench.contains("render_bot_session_custody_"),
        "bot custody strip should live docked above the composer input, not above the timeline"
    );
    let goal_pos = composer
        .find(".when_some(composer_goal, |this, goal|")
        .expect("composer should render the active goal tray");
    let bot_pos = composer
        .find(".when_some(bot_custody_strip, |this, strip|")
        .expect("composer should render the bot custody strip");
    let phone_pos = composer
        .find(".when_some(phone_control_strip, |this, strip|")
        .expect("composer should render the active phone control strip");
    assert!(goal_pos < bot_pos);
    assert!(bot_pos < phone_pos);
    assert!(
        composer.contains("|| bot_custody_strip.is_some()"),
        "bot custody strip should enable the composer seam shadow like the phone control strip"
    );
    let bot_mount = &composer[bot_pos..phone_pos];
    assert!(
        bot_mount.contains(".px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))"),
        "bot custody strip should share the queue tray's horizontal inset"
    );
    assert!(
        !bot_mount.contains(".pb_2()"),
        "bot custody strip should dock flush against the composer input without a bottom gap"
    );
    assert!(strip.contains(".rounded_tl(px(COMPOSER_SURFACE_RADIUS))"));
    assert!(strip.contains(".rounded_tr(px(COMPOSER_SURFACE_RADIUS))"));
    assert!(strip.contains(".border_b_0()"));
    assert!(strip.contains(".bg(composer_queue_surface_background("));
}

#[test]
fn continuation_clears_stale_errors_and_reconciles_the_session_snapshot() {
    let source = crate::app::app_source();
    let continuation = source
        .split_once("    fn continue_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn fork_session_at("))
        .map(|(body, _)| body)
        .expect("continuation action should remain inspectable");

    assert!(continuation.contains("self.set_session_turn_pending(&session_id, true);"));
    assert!(continuation.contains("self.agent_error = None;"));
    let notify = continuation
        .find("cx.notify();")
        .expect("continuation should repaint immediately");
    let dispatch = continuation
        .find("let runner = gpui_tokio::Tokio::spawn")
        .expect("continuation should remain asynchronous");
    assert!(notify < dispatch);
    assert!(
        continuation.contains(".open_session(session_id.clone())\n                .await")
            || continuation.contains("open_session(session_id.clone())"),
        "continuation should reconcile the session snapshot through the backend"
    );
    assert!(continuation.contains("this.upsert_session_snapshot(session.clone());"));
    let clear = continuation
        .find("this.set_session_turn_pending(&continued_session_id, false);")
        .expect("continuation should clear its per-session pending state");
    let completion_fence = continuation
        .find("if !agent_turn_completion_is_active(")
        .expect("continuation completion should remain session-fenced");
    assert!(clear < completion_fence);
    assert!(continuation.contains("composer_queue_ready_after_continuation_session_ids"));
    assert!(continuation.contains("self.resume_auto_continue(&session_id, cx);"));
    assert!(source.contains("flush_composer_queue_dispatches_after_continuation"));
}

#[test]
fn auto_continue_starts_once_for_each_incomplete_turn_snapshot() {
    assert!(auto_continue_should_start(
        true,
        AgentSessionState::Error,
        Some(false),
        false,
        false,
        None,
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        true,
        AgentSessionState::Error,
        Some(true),
        false,
        false,
        None,
        42,
        false
    ));
    assert!(auto_continue_should_start(
        true,
        AgentSessionState::Idle,
        Some(false),
        false,
        false,
        None,
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        true,
        AgentSessionState::Idle,
        None,
        false,
        false,
        None,
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        false,
        AgentSessionState::Error,
        Some(false),
        false,
        false,
        None,
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        true,
        AgentSessionState::Running,
        Some(false),
        true,
        false,
        None,
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        true,
        AgentSessionState::Error,
        Some(false),
        false,
        true,
        None,
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        true,
        AgentSessionState::Error,
        Some(false),
        false,
        false,
        Some(42),
        42,
        false
    ));
    assert!(auto_continue_should_start(
        true,
        AgentSessionState::Error,
        Some(false),
        false,
        false,
        Some(41),
        42,
        false
    ));
    assert!(!auto_continue_should_start(
        true,
        AgentSessionState::Error,
        Some(false),
        false,
        false,
        Some(41),
        42,
        true
    ));
}

#[test]
fn a_stop_pauses_only_the_turn_it_interrupted() {
    // A session that starts working from a settled state is a different
    // turn, so the pause a stop installed is lifted there.
    assert!(session_snapshot_starts_a_turn(
        AgentSessionState::Idle,
        AgentSessionState::Running
    ));
    assert!(session_snapshot_starts_a_turn(
        AgentSessionState::Error,
        AgentSessionState::Initializing
    ));
    // The interrupted turn only moves revision while it winds down, and
    // the settle that follows is exactly the revision the pause has to
    // suppress.
    assert!(!session_snapshot_starts_a_turn(
        AgentSessionState::Running,
        AgentSessionState::Running
    ));
    assert!(!session_snapshot_starts_a_turn(
        AgentSessionState::Initializing,
        AgentSessionState::Running
    ));
    assert!(!session_snapshot_starts_a_turn(
        AgentSessionState::Running,
        AgentSessionState::Idle
    ));

    let source = crate::app::app_source();
    let sync = source
        .split_once("    fn sync_auto_continue_for_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_auto_continue_countdown("))
        .map(|(body, _)| body)
        .expect("auto-continue sync should remain inspectable");
    // A running revision may not retire the stop's pause before the turn
    // settles into the revision the pause exists for.
    assert!(!sync.contains("self.auto_continue_paused_turn_session_ids\n                .remove("));

    let upsert = source
        .split_once("    fn upsert_session_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_turn_pending("))
        .map(|(body, _)| body)
        .expect("session snapshot reconciliation should remain inspectable");
    assert!(upsert.contains("session_snapshot_starts_a_turn(existing_state, session.state)"));
    assert!(upsert.contains("auto_continue_paused_turn_session_ids"));
}

#[test]
fn auto_continue_countdown_is_five_seconds_and_localized() {
    assert_eq!(AUTO_CONTINUE_COUNTDOWN_SECONDS, 5);
    assert_eq!(AUTO_CONTINUE_TICK_INTERVAL, Duration::from_secs(1));
    assert_eq!(
        auto_continue_countdown_label(locale::ResolvedLocale::En, 5),
        "Continue (5s)"
    );
    assert_eq!(
        auto_continue_countdown_label(locale::ResolvedLocale::ZhCn, 5),
        "继续（5 秒）"
    );
    assert_eq!(
        auto_continue_countdown_label(locale::ResolvedLocale::ZhTw, 5),
        "繼續（5 秒）"
    );
}

#[test]
fn auto_continue_failure_state_backs_off_and_circuit_breaks_identical_and_terminal_errors() {
    let mut transient = AutoContinueFailureState::default();
    assert_eq!(
        transient.next_countdown_seconds(),
        AUTO_CONTINUE_COUNTDOWN_SECONDS
    );
    assert!(!transient.circuit_broken);

    transient.record_failure(Some("acp_rpc_error"));
    assert!(!transient.circuit_broken);
    assert_eq!(transient.next_countdown_seconds(), 15);

    transient.record_failure(Some("acp_rpc_error"));
    assert!(!transient.circuit_broken);
    assert_eq!(transient.next_countdown_seconds(), 45);

    transient.record_failure(Some("acp_rpc_error"));
    assert!(
        transient.circuit_broken,
        "three identical failures must trip the auto-continue circuit breaker"
    );

    // Alternating different recoverable errors must also back off and cap.
    let mut alternating = AutoContinueFailureState::default();
    for index in 0..(AUTO_CONTINUE_MAX_TOTAL_CONSECUTIVE_FAILURES - 1) {
        let code = if index % 2 == 0 { "error_a" } else { "error_b" };
        alternating.record_failure(Some(code));
        assert!(!alternating.circuit_broken);
    }
    alternating.record_failure(Some("error_b"));
    assert!(alternating.circuit_broken);

    // A turn-fence mismatch must stop immediately without waiting for retries.
    let mut terminal = AutoContinueFailureState::default();
    terminal.record_failure(Some("turn_execution_identity_mismatch"));
    assert!(terminal.circuit_broken);
}

#[test]
fn auto_continue_sync_and_countdown_honor_terminal_error_and_circuit_breaker() {
    let source = crate::app::app_source();
    let sync = source
        .split_once("    fn sync_auto_continue_for_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_auto_continue_countdown("))
        .map(|(body, _)| body)
        .expect("auto-continue sync should remain inspectable");
    assert!(sync.contains("blocked_by_terminal_error"));
    assert!(sync.contains("circuit_broken"));

    let start = source
        .split_once("    fn start_auto_continue_countdown(")
        .and_then(|(_, tail)| tail.split_once("\n    fn tick_auto_continue_countdown("))
        .map(|(body, _)| body)
        .expect("auto-continue countdown start should remain inspectable");
    assert!(start.contains("next_countdown_seconds"));

    let tick = source
        .split_once("    fn tick_auto_continue_countdown(")
        .and_then(|(_, tail)| tail.split_once("\n    fn pause_next_auto_continue("))
        .map(|(body, _)| body)
        .expect("auto-continue countdown tick should remain inspectable");
    assert!(tick.contains("blocked_by_terminal_error"));
    assert!(tick.contains("circuit_broken"));
}

#[test]
fn auto_continue_restore_keeps_only_enabled_session_overrides() {
    let mut state = SessionUiState::default();
    state
        .auto_continue_session_overrides
        .insert("session_enabled".into(), true);
    state
        .auto_continue_session_overrides
        .insert("session_disabled".into(), false);

    assert_eq!(
        restored_auto_continue_session_ids(&state),
        BTreeSet::from(["session_enabled".into()])
    );
}

#[test]
fn auto_continue_startup_hydrates_project_defaults_for_loaded_sessions() {
    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn refresh_workspace_contexts("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    assert!(overview.contains("this.rehydrate_auto_continue_session_ids();"));

    let rehydrate = source
        .split_once("    fn rehydrate_auto_continue_session_ids(")
        .and_then(|(_, tail)| tail.split_once("\n    fn cache_auto_continue_turn_status("))
        .map(|(body, _)| body)
        .expect("auto-continue rehydration should remain inspectable");
    assert!(rehydrate.contains("project_auto_continue_enabled(&session.project_id)"));
    assert!(rehydrate.contains("auto_continue_session_overrides"));
    assert!(rehydrate.contains("self.auto_continue_session_ids = self"));
}

#[test]
fn the_settings_switch_turns_auto_continue_on_everywhere() {
    let workspace_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs");
    let settings = workspace_ui
        .split_once("pub fn render_session_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_archived_page("))
        .map(|(body, _)| body)
        .expect("NSH session settings should remain inspectable");
    assert!(settings.contains("auto_continue_enabled_by_default"));
    assert!(settings.contains("SettingsCommand::SetAutoContinueEnabledByDefault"));

    let source = crate::app::app_source();
    let snapshot_builder = source
        .split_once("    fn build_settings_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_nsh_host("))
        .map(|(body, _)| body)
        .expect("settings snapshot builder should remain inspectable");
    assert!(snapshot_builder.contains("wb.auto_continue_default_enabled()"));
    let handler = source
        .split_once("SettingsCommand::SetAutoContinueEnabledByDefault(enabled) =>")
        .and_then(|(_, tail)| tail.split_once("SettingsCommand::ClearAutoContinueOverrides =>"))
        .map(|(body, _)| body)
        .expect("auto-continue command handler should remain inspectable");
    assert!(
        handler.contains("set_auto_continue_default_for_all")
            || handler.contains("set_auto_continue_default_enabled")
    );

    let toggle = source
        .split_once("    fn set_auto_continue_default_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_project_auto_continue_enabled("))
        .map(|(body, _)| body)
        .expect("the global auto-continue switch should remain inspectable");
    assert!(toggle.contains("self.auto_continue_enabled_by_default = enabled"));
    assert!(toggle.contains("self.ui_state.session.auto_continue_enabled_by_default"));
    assert!(toggle.contains("auto_continue_disabled_project_ids.clear()"));
    // Flipping the default must not write the rows as if the reader had
    // clicked each one; the override writer is the only place that does.
    assert!(toggle.contains("self.reconcile_auto_continue_for_session(&session_id, cx)"));
    assert!(!toggle.contains("set_auto_continue_enabled("));

    let project = source
        .split_once("    fn project_auto_continue_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn auto_continue_default_enabled("))
        .map(|(body, _)| body)
        .expect("the project default should remain inspectable");
    assert!(project.contains("self.auto_continue_enabled_by_default"));
    assert!(project.contains("auto_continue_disabled_project_ids"));

    let create = source
        .split_once("    fn open_pending_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_pending_new_session_workspace("))
        .map(|(body, _)| body)
        .expect("session creation should remain inspectable");
    assert!(create.contains("self.auto_continue_enabled_by_default"));
    assert!(create.contains("self.auto_continue_session_ids"));
}

#[test]
fn auto_continue_ui_supports_session_scoping_countdown_and_pause() {
    let source = crate::app::app_source();
    assert!(source.contains("auto_continue_default_project_ids"));
    let state = source
        .split_once("    fn auto_continue_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sidebar_workspace_groups("))
        .map(|(body, _)| body)
        .expect("auto-continue state should remain inspectable");
    assert!(state.contains("auto_continue_session_ids"));
    assert!(state.contains("auto_continue_paused_session_ids"));
    assert!(state.contains("auto_continue_paused_turn_session_ids"));
    assert!(state.contains("auto_continue_turn_statuses"));
    assert!(state.contains("probe_auto_continue_turn_status"));
    assert!(state.contains("session_updated_at_ms"));
    assert!(state.contains("AUTO_CONTINUE_COUNTDOWN_SECONDS"));
    assert!(state.contains("this.tick_auto_continue_countdown"));
    assert!(state.contains("self.pause_auto_continue(&session_id, cx);"));
    assert!(state.contains("self.continue_session_by_id("));
    assert!(state.contains("fn resume_auto_continue("));

    let pause = source
        .split_once("    fn pause_auto_continue(")
        .and_then(|(_, tail)| tail.split_once("\n    fn activate_continue_button("))
        .map(|(body, _)| body)
        .expect("manual auto-continue pause should remain inspectable");
    // Pausing suspends auto-continue while keeping the persisted
    // preference: a restart must not silently resume the countdown.
    assert!(pause.contains("auto_continue_paused_session_ids"));
    assert!(!pause.contains("set_auto_continue_enabled"));
    assert!(pause.contains("fn resume_auto_continue("));

    let interrupt = source
        .split_once("    fn interrupt_session_with_queue_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("manual interruption should remain inspectable");
    // A stop pauses the turn it interrupted, not the session: the
    // preference stays on, and only the reader's own pause or switch may
    // suspend or cancel it.
    assert!(interrupt.contains("self.pause_next_auto_continue(&session_id, cx)"));
    assert!(!interrupt.contains("self.pause_auto_continue("));
    assert!(!interrupt.contains("set_auto_continue_enabled"));

    let pause_next = source
        .split_once("    fn pause_next_auto_continue(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Writes the stop's hold"))
        .map(|(body, _)| body)
        .expect("the stop's turn-scoped pause should remain inspectable");
    assert!(pause_next.contains("auto_continue_paused_turn_session_ids"));
    // The stop's hold is durably recorded in its own set, so a relaunch
    // cannot continue the turn the reader stopped — while the pause set
    // stays the pause button's alone.
    assert!(pause_next.contains("auto_continue_stopped_session_ids"));
    assert!(!pause_next.contains("auto_continue_paused_session_ids"));
    assert!(!pause_next.contains("set_auto_continue_enabled"));

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains("Switch::new(\"auto-continue-agent\")"));
    assert!(composer.contains(".checked(auto_continue_enabled)"));
    assert!(composer.contains("button.icon(IconName::Pause)"));
    assert!(composer.contains("auto_continue_countdown_label"));
    assert!(composer.contains("continuation_available"));
    assert!(composer.contains("auto_continue_remaining.is_none()"));
    assert!(composer.contains("this.activate_continue_button(cx)"));
    // Rendering reads what the event paths cached; it never drives the
    // probe itself. A session group renders a composer per pane, so syncing
    // here re-entered the probe once per pane, per frame, and the probe's
    // completion repainted the window — the workbench never reached an idle
    // frame and the wasted work grew with the number of panes.
    assert!(!composer.contains("sync_auto_continue_for_session"));
    assert!(composer.contains("cached_auto_continue_turn_status"));
    let probe = source
        .split_once("    fn probe_auto_continue_turn_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_auto_continue_enabled("))
        .map(|(body, _)| body)
        .expect("the completion probe should remain inspectable");
    // A probe that cannot answer for a revision is retried on a backoff,
    // not once per sync.
    assert!(probe.contains("auto_continue_probe_attempts"));
    assert!(probe.contains("AUTO_CONTINUE_PROBE_RETRY_BACKOFF"));

    let sidebar = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("sidebar session renderer should remain inspectable");
    assert!(sidebar.contains("let context_auto_continue_id = session.id.clone();"));
    assert!(sidebar.contains("PopupMenuItem::new(auto_continue_label"));
    assert!(sidebar.contains(".checked(auto_continue_enabled)"));
    assert!(sidebar.contains("this.set_auto_continue_enabled("));
    assert!(sidebar.contains("auto_continue_paused,"));
    // The paused mark belongs to the status column every row paints.
    let status_column = source
        .split_once("    fn render_sidebar_status_column(")
        .and_then(|(_, tail)| tail.split_once("\n    #[allow(clippy::too_many_arguments)]"))
        .map(|(body, _)| body)
        .expect("the session status column should remain inspectable");
    assert!(status_column.contains("icons/vibex/pause.svg"));
    assert!(status_column.contains(".when(auto_continue_paused, |this| {"));

    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("sidebar project renderer should remain inspectable");
    let project_menu = source
        .split_once("    fn build_sidebar_project_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("project menu builder should remain inspectable");
    assert!(project_menu.contains("PopupMenuItem::new(auto_continue_label)"));
    assert!(project_menu.contains(".checked(auto_continue_enabled)"));
    assert!(project_menu.contains("this.set_project_auto_continue_enabled("));
    assert!(project.contains("Self::build_sidebar_project_menu("));

    let project_toggle = source
        .split_once("    fn set_project_auto_continue_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn auto_continue_enabled("))
        .map(|(body, _)| body)
        .expect("project auto-continue toggle should remain inspectable");
    assert!(project_toggle.contains("session.project_id.as_str() == project_id.as_str()"));
    assert!(project_toggle.contains("self.reconcile_auto_continue_for_session(&session_id, cx)"));
    assert!(project_toggle.contains("self.ui_state.session.auto_continue_project_ids"));
    assert!(project_toggle.contains("self.queue_ui_state()"));

    let upsert = source
        .split_once("    fn upsert_session_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_turn_pending("))
        .map(|(body, _)| body)
        .expect("session snapshot reconciliation should remain inspectable");
    assert!(upsert.contains("self.project_auto_continue_enabled(&session.project_id)"));
    assert!(upsert.contains("auto_continue_session_overrides"));
    assert!(upsert.contains("self.auto_continue_session_ids"));
    assert!(upsert.contains("existing_state != session.state"));

    let pending = source
        .split_once("    fn set_session_turn_pending(")
        .and_then(|(_, tail)| tail.split_once("\n    fn project_auto_continue_enabled("))
        .map(|(body, _)| body)
        .expect("turn-pending reconciliation should remain inspectable");
    assert!(pending.contains("self.auto_continue_handled_turns.remove"));
    assert!(pending.contains("self.auto_continue_turn_statuses.remove"));
    assert!(pending.contains("self.auto_continue_probe_tasks.remove"));
    assert!(pending.contains("self.cancel_auto_continue_countdown(session_id)"));

    let session_toggle = source
        .split_once("    fn set_auto_continue_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_auto_continue_for_session("))
        .map(|(body, _)| body)
        .expect("session auto-continue toggle should remain inspectable");
    assert!(session_toggle.contains("auto_continue_session_overrides"));
    assert!(session_toggle.contains("self.queue_ui_state()"));
}

#[test]
fn auto_continue_reconciles_an_unjudged_revision_off_the_authority() {
    let source = crate::app::app_source();
    let probe = source
        .split_once("    fn probe_auto_continue_turn_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_auto_continue_enabled("))
        .map(|(body, _)| body)
        .expect("the completion probe should remain inspectable");
    // An answer that cannot judge its revision is asked again by the probe
    // itself, on a budget: a background session has no other reader, so a
    // read that raced the turn's own write must not strand the countdown
    // until the reader happens to reselect the session.
    assert!(probe.contains("AUTO_CONTINUE_PROBE_MAX_ATTEMPTS"));
    assert!(probe.contains("auto_continue_probe_retry_allowed"));
    assert!(probe.contains("AUTO_CONTINUE_PROBE_RETRY_BACKOFF"));
    assert!(probe.contains("retry_auto_continue_probe"));
    assert!(probe.contains("auto_continue_probe_attempts"));

    let retry = source
        .split_once("    fn retry_auto_continue_probe(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Records one completion-probe attempt"))
        .map(|(body, _)| body)
        .expect("the completion-probe retry should remain inspectable");
    // The retry reads the revision it fires for, and an answer already on
    // its way for the session owns it.
    assert!(retry.contains("registered_session(session_id.as_str())"));
    assert!(retry.contains("auto_continue_probe_tasks"));
    assert!(retry.contains("contains_key"));
    assert!(retry.contains("start_auto_continue_probe"));

    let start = source
        .split_once("    fn start_auto_continue_probe(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Re-asks for a session's turn outcome"))
        .map(|(body, _)| body)
        .expect("the completion-probe attempt should remain inspectable");
    // The wait outlives the probe: its own handle is dropped with the
    // probe entry, and dropping a task cancels it.
    assert!(start.contains("AUTO_CONTINUE_PROBE_RETRY_BACKOFF"));
    assert!(start.contains("timer("));
    assert!(start.contains(".detach();"));

    let sync = source
        .split_once("    fn sync_auto_continue_for_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_auto_continue_countdown("))
        .map(|(body, _)| body)
        .expect("auto-continue sync should remain inspectable");
    // Only a verdict settles a revision: an answer with no verdict probes
    // again instead of latching as "needs no continuation".
    assert!(sync.contains("let settled_status = cached_status"));
    assert!(sync.contains("settled_status.is_none()"));
    assert!(sync.contains("self.probe_auto_continue_turn_status(session_id.clone()"));

    // A load's window is attributed to the revision it was asked for, so a
    // turn that ends while the read runs is not judged by the previous
    // turn's tail — and both authorities reconcile it, not just the native
    // one.
    for (loader, next) in [
        (
            "    fn load_agent_session_timeline(",
            "\n    fn refresh_selected_agent_timeline(",
        ),
        (
            "    fn load_agent_session_timeline_remote(",
            "\n    fn load_agent_session_timeline(",
        ),
    ] {
        let load = source
            .split_once(loader)
            .and_then(|(_, tail)| tail.split_once(next))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{loader} should remain inspectable"));
        assert!(load.contains("let load_revision = self"));
        assert!(load.contains("cache_auto_continue_turn_status("));
        assert!(load.contains("session_updated_at_ms"));
        // The cache decides what a page may do to a revision. A loader that
        // cancelled the probe itself would undo that guard behind its back:
        // a page which ends mid-turn carries no verdict, and the probe is
        // then the only reader left that can judge the revision.
        assert!(!load.contains("auto_continue_probe_tasks.remove"));
    }

    // Only a verdict settles a revision and retires its probe. A page that
    // ends mid-turn carries no verdict, so treating it as one — by
    // overwriting the cached verdict or by cancelling the probe — is what
    // left an enabled session restored onto an unfinished turn without a
    // countdown until the reader happened to reselect it.
    let cache = source
        .split_once("    fn cache_auto_continue_turn_status(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Flags a waiting auto-send queue"))
        .map(|(body, _)| body)
        .expect("the turn-status cache should remain inspectable");
    assert!(cache.contains("let judged_revision = ended_normally.is_some();"));
    assert!(cache.contains("status.ended_normally.is_some()"));
    assert!(cache.contains("if judged_revision"));
    let live = source
        .split_once("    fn apply_timeline_events_to_borrowed_view(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    /// Refetches one session's authoritative timeline, selected or not.",
            )
        })
        .map(|(body, _)| body)
        .expect("live timeline folding should remain inspectable");
    // A view that owes an authoritative refetch is not the session's tail,
    // so its last conversational item cannot judge the current revision.
    assert!(live.contains("!self.timeline.needs_authoritative_refetch"));

    let batch = source
        .split_once("    fn apply_live_timeline_batch(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    /// Applies one session's live events to the view currently borrowed.",
            )
        })
        .map(|(body, _)| body)
        .expect("live batches should remain inspectable");
    // A session no view shows still reconciles its turn boundary from the
    // batch that carries it, because that batch is its only notice.
    assert!(batch.contains("self.auto_continue_enabled(&session_id)"));
    assert!(batch.contains("self.sync_auto_continue_for_session(&session_id, cx);"));
}

#[test]
fn failed_composer_submission_reconciles_session_before_auto_continue() {
    let source = crate::app::app_source();
    let dispatch = source
        .split_once("    fn dispatch_composer_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn maybe_dispatch_next_composer_queue_message(")
        })
        .map(|(body, _)| body)
        .expect("Composer dispatch should remain inspectable");

    assert!(!dispatch.contains("outcome?;"));
    assert!(dispatch.contains("let session = runtime"));
    assert!(dispatch.contains("(outcome, session)"));
    assert!(dispatch.contains("if let Ok((_, Some(session))) = &outcome"));
    assert!(dispatch.contains("Ok((Err(error), _))"));

    let reconcile = dispatch
        .find("this.upsert_session_snapshot(session.clone());")
        .expect("the authoritative session snapshot should be reconciled");
    let clear_pending = dispatch
        .find("this.set_session_turn_pending(&submitted_session_id, false);")
        .expect("the local pending state should be cleared");
    let auto_continue = dispatch
        .find("this.sync_auto_continue_for_session(&submitted_session_id, cx);")
        .expect("auto continue should observe the reconciled error state");
    assert!(reconcile < clear_pending && clear_pending < auto_continue);

    // A new user message reactivates the session, so it must clear the
    // persisted auto-continue pause after the turn becomes pending.
    let turn_pending = dispatch
        .find("self.set_session_turn_pending(&session_id, true);")
        .expect("the new turn should become pending");
    let resume = dispatch
        .find("self.resume_auto_continue(&session_id, cx);")
        .expect("a new message should lift a persisted auto-continue pause");
    assert!(turn_pending < resume);
}

#[test]
fn composer_submission_projects_user_turn_before_background_runtime_wait() {
    let source = crate::app::app_source();
    let dispatch = source
        .split_once("    fn dispatch_composer_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn maybe_dispatch_next_composer_queue_message(")
        })
        .map(|(body, _)| body)
        .expect("Composer dispatch should remain inspectable");

    let pending = dispatch
        .find("self.set_session_turn_pending(&session_id, true);")
        .expect("submission should immediately project the Agent as running");
    let optimistic = dispatch
        .find("self.install_optimistic_user_message(optimistic_message);")
        .expect("submission should immediately project the user message");
    let repaint = dispatch[pending..]
        .find("cx.notify();")
        .map(|offset| pending + offset)
        .expect("the optimistic projection should request an immediate repaint");
    let background = dispatch
        .find("let runner = gpui_tokio::Tokio::spawn(cx, async move")
        .expect("runtime preparation and prompt dispatch should stay in the background");

    assert!(pending < optimistic);
    assert!(optimistic < repaint);
    assert!(repaint < background);
    assert!(!dispatch.contains("discard_optimistic_user_message"));
}

#[test]
fn agent_turn_completion_is_fenced_by_generation_and_session() {
    let session = VibexSessionId::parse("session_active").unwrap();
    let other = VibexSessionId::parse("session_other").unwrap();

    assert!(agent_turn_completion_is_active(
        7,
        7,
        Some(&session),
        &session
    ));
    assert!(!agent_turn_completion_is_active(
        8,
        7,
        Some(&session),
        &session
    ));
    assert!(!agent_turn_completion_is_active(
        7,
        7,
        Some(&other),
        &session
    ));
    assert!(!agent_turn_completion_is_active(7, 7, None, &session));
}

#[test]
fn pending_agent_turn_stays_armed_through_pre_dispatch_idle_updates() {
    let make_session =
        |state: AgentSessionState, updated_at_ms: i64, last_message_at_ms: i64| AgentSession {
            id: VibexSessionId::parse("session_cloned").unwrap(),
            title: "readme".to_string(),
            project_id: ProjectId::parse("project_1").unwrap(),
            workspace_id: WorkspaceId::parse("workspace_1").unwrap(),
            workspace_root: "/tmp/ws".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("antigravity").unwrap(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
            tools: SessionToolSettings::default(),
            state,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1_000,
            updated_at_ms,
            last_message_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
        };

    let initial_cloned = make_session(AgentSessionState::Idle, 2_000, 1_900);
    let armed = Some(PendingAgentTurnRevision::from_session(&initial_cloned));

    // Runtime preparation (or a model switch before dispatch) bumps
    // `updated_at_ms` while the session still reads `Idle` and before the
    // new user message advances `last_message_at_ms`.
    let preparing_idle = make_session(AgentSessionState::Idle, 3_000, 1_900);
    assert!(!pending_agent_turn_settled_by_snapshot(
        armed,
        &preparing_idle
    ));

    // Active / initializing states never settle a pending turn.
    for state in [
        AgentSessionState::Initializing,
        AgentSessionState::Running,
        AgentSessionState::NeedsInput,
    ] {
        let active = make_session(state, 3_500, 3_400);
        assert!(!pending_agent_turn_settled_by_snapshot(armed, &active));
    }

    // Fast turn or overview-only settle: both `updated_at_ms` and
    // `last_message_at_ms` moved past the armed anchor.
    let settled_idle = make_session(AgentSessionState::Idle, 4_000, 3_900);
    assert!(pending_agent_turn_settled_by_snapshot(armed, &settled_idle));

    // Terminal states settle as soon as `updated_at_ms` advances, even if
    // prompt dispatch failed before writing a timeline message.
    for state in [
        AgentSessionState::Error,
        AgentSessionState::Closed,
        AgentSessionState::Archived,
    ] {
        let terminal = make_session(state, 3_100, 1_900);
        assert!(pending_agent_turn_settled_by_snapshot(armed, &terminal));
    }

    // Steering an already-running session (or resuming NeedsInput) arms
    // from an active state and may settle to Idle without another message
    // timestamp bump (for example on interrupt/cancel).
    let active_session = make_session(AgentSessionState::Running, 5_000, 4_900);
    let armed_from_active = Some(PendingAgentTurnRevision::from_session(&active_session));
    let interrupted_idle = make_session(AgentSessionState::Idle, 5_500, 4_900);
    assert!(pending_agent_turn_settled_by_snapshot(
        armed_from_active,
        &interrupted_idle
    ));
}

#[test]
fn pending_agent_turn_after_interrupt_waits_for_new_running_admission() {
    let make_session =
        |state: AgentSessionState, updated_at_ms: i64, last_message_at_ms: i64| AgentSession {
            id: VibexSessionId::parse("session_send_now_1").unwrap(),
            title: "Send now".to_string(),
            project_id: ProjectId::parse("project_1").unwrap(),
            workspace_id: WorkspaceId::parse("workspace_1").unwrap(),
            workspace_root: "/tmp/ws".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("antigravity").unwrap(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
            tools: SessionToolSettings::default(),
            state,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1_000,
            updated_at_ms,
            last_message_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
        };

    // Turn 1 was interrupted (`Idle` at T_interrupt = 2_000) while its backend
    // unwind is still appending trailing events. Send-now dispatches Turn 2
    // against that `Idle` snapshot and waits for Turn 2 to be admitted.
    let interrupt_idle = make_session(AgentSessionState::Idle, 2_000, 1_900);
    let mut armed =
        PendingAgentTurnRevision::from_session(&interrupt_idle).awaiting_running_admission();

    // Turn 1's late unwind writes a trailing cancel notice + `Idle`/`Error`
    // with both timestamps bumped past the interrupt snapshot.
    let predecessor_unwind_idle = make_session(AgentSessionState::Idle, 2_400, 2_350);
    armed.observe_snapshot(&predecessor_unwind_idle);
    assert!(!pending_agent_turn_settled_by_snapshot(
        Some(armed),
        &predecessor_unwind_idle
    ));
    let predecessor_unwind_error = make_session(AgentSessionState::Error, 2_450, 2_350);
    armed.observe_snapshot(&predecessor_unwind_error);
    assert!(!pending_agent_turn_settled_by_snapshot(
        Some(armed),
        &predecessor_unwind_error
    ));

    // A stale `Running` snapshot from before the interrupt must not unlock
    // the post-interrupt admission fence.
    let stale_running = make_session(AgentSessionState::Running, 1_950, 1_900);
    armed.observe_snapshot(&stale_running);
    assert!(armed.awaits_running_admission);
    assert!(!pending_agent_turn_settled_by_snapshot(
        Some(armed),
        &predecessor_unwind_idle
    ));

    // Once Turn 2 is admitted as `Running`, the fence clears and Turn 2's
    // own subsequent `Idle` (or `Error`) settles the pending flag.
    let replacement_running = make_session(AgentSessionState::Running, 2_600, 2_550);
    armed.observe_snapshot(&replacement_running);
    assert!(!armed.awaits_running_admission);
    assert!(!pending_agent_turn_settled_by_snapshot(
        Some(armed),
        &replacement_running
    ));
    let replacement_settled_idle = make_session(AgentSessionState::Idle, 3_000, 2_550);
    assert!(pending_agent_turn_settled_by_snapshot(
        Some(armed),
        &replacement_settled_idle
    ));
    let replacement_settled_error = make_session(AgentSessionState::Error, 3_000, 2_550);
    assert!(pending_agent_turn_settled_by_snapshot(
        Some(armed),
        &replacement_settled_error
    ));

    // Archiving or closing the session still settles even before admission.
    let fresh_armed =
        PendingAgentTurnRevision::from_session(&interrupt_idle).awaiting_running_admission();
    let closed = make_session(AgentSessionState::Closed, 2_500, 1_900);
    assert!(pending_agent_turn_settled_by_snapshot(
        Some(fresh_armed),
        &closed
    ));
}

#[test]
fn send_now_after_interrupt_suppresses_auto_continue_bar_flash() {
    let source = crate::app::app_source();

    let dispatch = source
        .split_once("    fn dispatch_admitted_composer_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn probe_composer_queue_turn_status("))
        .map(|(body, _)| body)
        .expect("admitted composer dispatch should remain inspectable");
    assert!(
        dispatch.contains("let turn_generation = self.begin_session_turn_generation(&session_id);")
    );
    assert!(dispatch.contains("behavior == ComposerQueueDispatchBehavior::AfterInterrupt"));
    assert!(dispatch.contains("self.mark_pending_turn_awaits_running_admission(&session_id);"));
    let generation_guard = dispatch
        .find("if !turn_is_current {")
        .expect("admitted composer dispatch should fence superseded completions");
    let clear_pending = dispatch
        .find("this.set_session_turn_pending(&submitted_session_id, false);")
        .expect("admitted composer dispatch should clear pending for current turns");
    assert!(generation_guard < clear_pending);

    let remote_dispatch = source
        .split_once("    fn dispatch_composer_message_remote(")
        .and_then(|(_, tail)| tail.split_once("\n    fn agent_session_is_active("))
        .map(|(body, _)| body)
        .expect("remote composer dispatch should remain inspectable");
    assert!(remote_dispatch.contains("delivery == UserMessageDelivery::Resend"));
    assert!(
        remote_dispatch.contains("self.mark_pending_turn_awaits_running_admission(&session_id);")
    );
    assert!(remote_dispatch.contains("if !turn_is_current {"));

    let interrupt = source
        .split_once("    fn interrupt_session_with_queue_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Sends a queued message"))
        .map(|(body, _)| body)
        .expect("interrupt handler should remain inspectable");
    assert!(interrupt.contains("let turn_generation = self.session_turn_generation(&session_id);"));
    assert!(interrupt.contains("if turn_is_current"));

    let sync = source
        .split_once("    fn sync_auto_continue_for_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_auto_continue_countdown("))
        .map(|(body, _)| body)
        .expect("auto-continue sync should remain inspectable");
    assert!(sync.contains("!self.session_turn_pending(session_id)"));
    assert!(sync.contains("!steering_dispatch_pending"));

    let queue_probe = source
        .split_once("    fn probe_composer_queue_turn_status(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn maybe_dispatch_next_composer_queue_message(")
        })
        .map(|(body, _)| body)
        .expect("composer queue turn probe should remain inspectable");
    assert!(queue_probe.contains("self.session_turn_pending(session_id)"));
    assert!(queue_probe.contains("composer_queue_steering_dispatches"));

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains("let steering_dispatch_pending ="));
    assert!(composer.contains("let continuation_available = !steering_dispatch_pending"));
}

#[test]
fn composer_only_renders_actionable_submission_outcomes() {
    for status in [
        MessageSubmissionStatus::AwaitingRuntime,
        MessageSubmissionStatus::ReadyToDispatch,
        MessageSubmissionStatus::AboutToPrompt,
        MessageSubmissionStatus::Dispatched,
        MessageSubmissionStatus::Completed,
        MessageSubmissionStatus::AmbiguousPromptDispatch,
    ] {
        assert!(!composer_submission_status_is_actionable(status));
    }
    for status in [
        MessageSubmissionStatus::Failed,
        MessageSubmissionStatus::Cancelled,
    ] {
        assert!(composer_submission_status_is_actionable(status));
    }
}

#[test]
fn failed_submission_after_prompt_dispatch_does_not_render_message_not_sent() {
    let selection = SessionRuntimeSelection::provider(
        AgentId::parse("pi").unwrap(),
        ProviderProfileId::parse("provider_pi_local").unwrap(),
        "pi_model",
    );
    let state = |status: MessageSubmissionStatus,
                 dispatched_at_ms: Option<i64>|
     -> MessageSubmissionState {
        MessageSubmissionState {
            submission_id: MessageSubmissionId::new(),
            session_id: VibexSessionId::parse("session_submission").unwrap(),
            message_idempotency_key: "submission-key".to_string(),
            submission_sequence: 1,
            desired_runtime: selection.clone(),
            required_switch_id: None,
            status,
            user_message_timeline_item_id: None,
            error_code: None,
            error_detail_redacted: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            dispatched_at_ms,
        }
    };

    let dispatched = state(MessageSubmissionStatus::Failed, Some(42));
    assert!(composer_submission_failure_reached_provider(&dispatched));

    let undelivered = state(MessageSubmissionStatus::Failed, None);
    assert!(!composer_submission_failure_reached_provider(&undelivered));

    let cancelled = state(MessageSubmissionStatus::Cancelled, Some(42));
    assert!(!composer_submission_failure_reached_provider(&cancelled));
}

#[test]
fn ambiguous_submission_uses_a_top_centered_click_dismissable_autohide_notification() {
    let source = crate::app::app_source();
    let hint_layer = include_str!("../../hint_layer.rs");
    let hint_layer = hint_layer
        .split_once("impl Render for HintLayer {")
        .and_then(|(_, tail)| tail.split_once("\nimpl RootPlugin"))
        .map(|(body, _)| body)
        .expect("the hint layer should remain inspectable");
    assert!(hint_layer.contains(".top_0()"));
    assert!(hint_layer.contains(".left_0()"));
    assert!(hint_layer.contains(".right_0()"));
    assert!(hint_layer.contains(".justify_center()"));
    assert!(hint_layer.contains(".child(self.list.clone())"));
    assert!(
        hint_layer.contains(".with_priority(HINT_LAYER_PRIORITY)"),
        "the layer must be a deferred draw, or an open dialog paints over the hint"
    );

    let workbench_setup = source
        .split_once("    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_runtime_start("))
        .map(|(body, _)| body)
        .expect("workbench setup should remain inspectable");
    assert!(
        workbench_setup
            .contains("Theme::global_mut(cx).notification.placement = Anchor::TopCenter;")
    );

    let reconciliation = source
        .split_once("    fn apply_submission_states(")
        .and_then(|(_, tail)| tail.split_once("\n    fn dismiss_submission_status("))
        .map(|(body, _)| body)
        .expect("submission reconciliation should remain inspectable");
    assert!(reconciliation.contains("NotificationType::Warning"));
    assert!(reconciliation.contains("hint_notification("));
    assert!(reconciliation.contains("ambiguous_message_submission_notice()"));
    assert!(reconciliation.contains(".id::<AmbiguousMessageSubmissionNotification>()"));
    assert!(reconciliation.contains(".autohide(true)"));
    assert!(reconciliation.contains("hint_layer::push("));

    let renderer = source
        .split_once("    fn render_submission_statuses(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_inline_composer_attachments("))
        .map(|(body, _)| body)
        .expect("submission status renderer should remain inspectable");
    assert!(!renderer.contains("AmbiguousPromptDispatch"));
    assert!(!renderer.contains("发送结果不确定"));
    assert!(!renderer.contains("Review the Timeline before sending again"));
}

/// A dialog that is still open when a hint is pushed must not hide it: the
/// dialog's backdrop is a deferred draw, and the workbench defers its hint
/// layer above that band, so the hint only stays readable while that
/// priority holds. This asserts the hint's quad reaches the scene after the
/// dialog body's quad, which is the paint order that keeps it readable.
#[gpui::test]
fn the_hint_layer_paints_above_an_open_dialog(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| {
        let theme = Theme::global_mut(cx);
        theme.notification.placement = Anchor::TopCenter;
        // The card paints the popover surface, so giving that token the
        // probe's hue is what makes the hint's quad findable in the scene.
        // The dialog behind it paints the background token instead.
        theme.tokens.popover = Hsla {
            h: 0.77,
            s: 1.0,
            l: 0.5,
            a: 1.0,
        }
        .into();
        // The card's enter animation is wall-clock driven, and a card still
        // on its way in is culled above the viewport — where the paint order
        // of its quad says nothing about what a reader sees. Reduced motion
        // rests it where it belongs, so the scene holds the quads that can
        // actually cover each other.
        cx.set_reduce_motion(true);
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        let probe = cx.new(|_| HintLayerOrderProbe);
        Root::new(probe, window, cx)
    });

    cx.update(|window, cx| {
        window.open_dialog(cx, |dialog, _, _| {
            dialog
                .overlay(true)
                .w(px(320.0))
                .h(px(200.0))
                .content(|content, _, _| {
                    content.child(div().size_full().bg(Hsla {
                        h: 0.33,
                        s: 1.0,
                        l: 0.5,
                        a: 1.0,
                    }))
                })
        });
    });
    for _ in 0..2 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    cx.update(|window, cx| {
        hint_layer::push(
            window,
            hint_notification(NotificationType::Warning, "Paint order probe").autohide(false),
            cx,
        );
    });
    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    cx.update(|window, _| {
        let quads = window.painted_quads();
        let dialog = quads
            .iter()
            .rposition(|quad| painted_quad_has_hue(quad, 0.33))
            .expect("the dialog body should be painted");
        let notification = quads
            .iter()
            .rposition(|quad| painted_quad_has_hue(quad, 0.77))
            .expect("the hint should be painted");
        assert!(
            notification > dialog,
            "the hint must paint after the dialog body: dialog quad at {dialog}, hint quad at {notification}"
        );
    });
}

/// A hint's message is only worth showing if it can leave the app, and the
/// one gesture that does that is the copy button the hint carries.
#[gpui::test]
fn a_hint_message_is_copied_by_its_button(cx: &mut TestAppContext) {
    let message = "Could not save settings: permission denied";
    let (cx, anchor_focus) = hint_window(message, cx);
    let bounds = cx
        .debug_bounds("hint-message-copy")
        .expect("the hint copy button should be laid out");

    cx.simulate_click(bounds.center(), Modifiers::none());

    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(message.to_string()),
        "the copy button should put the whole hint message on the clipboard"
    );

    // Pressing the button is also a click on the card, which dismisses it.
    // The hint must survive: dismissing here would take the message off the
    // screen with nothing left to read or copy again.
    cx.background_executor.advance_clock(HINT_DISMISS_SETTLE);
    cx.run_until_parked();
    assert_eq!(
        mounted_hint_count(cx),
        1,
        "copying a hint must not dismiss it"
    );

    // A button takes focus on mouse down unless the press is prevented, and
    // this one must leave the caret where the user was typing.
    assert!(
        cx.update(|window, _| anchor_focus.is_focused(window)),
        "copying a hint must not take the focus the user is typing at"
    );
}

/// One failed send reaches the layer twice: as its timeline error and as the
/// failure the send came back with. Both have to end up on one card that names
/// the Agent, and that card has to copy what each report knew: only the
/// timeline holds the provider's own words.
#[gpui::test]
fn one_sessions_failure_reports_share_a_card_that_copies_every_detail(cx: &mut TestAppContext) {
    let provider = "codex_error: Selected model is at capacity.";
    let note = "Session created; initial message failed: codex_error: recoverable failure";
    let failure = |session: &str, detail: &str| {
        agent_failure_hint(session, "Codex", detail.to_string()).autohide(false)
    };
    let (cx, _) = hint_window_with(failure("session-a", provider), cx);

    cx.update(|window, cx| hint_layer::push(window, failure("session-a", note), cx));
    settle_hints(cx);
    assert_eq!(mounted_hint_count(cx), 1, "one failure is one card");
    let message = cx.update(|window, cx| {
        let list = hint_layer::list(window, cx).expect("the hint layer should be mounted");
        list.read(cx).hints()[0].message().to_string()
    });
    assert_eq!(message, agent_failure_body("Codex"));

    // A report repeated word for word adds nothing to the clipboard.
    cx.update(|window, cx| hint_layer::push(window, failure("session-a", provider), cx));
    settle_hints(cx);
    let bounds = cx
        .debug_bounds("hint-message-copy")
        .expect("the hint copy button should be laid out");
    cx.simulate_click(bounds.center(), Modifiers::none());
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(format!("{provider}\n{note}")),
        "the copy button should hold what both reports knew"
    );

    cx.update(|window, cx| hint_layer::push(window, failure("session-b", note), cx));
    settle_hints(cx);
    assert_eq!(
        mounted_hint_count(cx),
        2,
        "another session's failure is not the same failure"
    );
}

/// A failed turn stays on the session's timeline, so its card may hide
/// itself, including after a second report took it over. A message that never
/// reached the provider has no timeline item: its card is the only account of
/// the failure, and hiding it would take the details with it.
#[gpui::test]
fn only_a_failure_the_timeline_keeps_hides_its_card(cx: &mut TestAppContext) {
    let report = |session: &str, detail: &str, ended_a_turn: bool| {
        agent_failure_hint(session, "Codex", detail.to_string()).autohide(ended_a_turn)
    };
    let (cx, _) = hint_window_with(report("never-dispatched", "note", false), cx);
    cx.update(|window, cx| {
        hint_layer::push(window, report("failed-turn", "item", true), cx);
        hint_layer::push(window, report("failed-turn", "note", true), cx);
    });
    settle_hints(cx);
    assert_eq!(mounted_hint_count(cx), 2);

    for _ in 0..8 {
        cx.background_executor.advance_clock(Duration::from_secs(1));
        settle_hints(cx);
    }
    assert_eq!(
        mounted_hint_count(cx),
        1,
        "the failed turn's card hides itself and the sole account stays"
    );
}

/// The copy button must not cost the hint its click-to-dismiss behavior.
#[gpui::test]
fn a_click_on_a_hint_message_still_dismisses_it(cx: &mut TestAppContext) {
    let (cx, anchor_focus) = hint_window("Saved", cx);
    let bounds = cx
        .debug_bounds("hint-message-text")
        .expect("the hint message should be laid out");

    cx.simulate_click(bounds.center(), Modifiers::none());

    assert!(
        cx.update(|window, _| anchor_focus.is_focused(window)),
        "a click must not move the focus the user is typing at"
    );
    cx.background_executor.advance_clock(HINT_DISMISS_SETTLE);
    cx.run_until_parked();
    assert_eq!(
        mounted_hint_count(cx),
        0,
        "a click on the message still dismisses the hint"
    );
}

/// The kit's close button used to be the card's only visible dismiss
/// affordance, in its top right corner. The card itself has taken that job,
/// so a press anywhere on it — including the trailing corner the × sat in —
/// has to dismiss the hint, with the copy button the one exception.
#[gpui::test]
fn a_click_on_the_card_corner_dismisses_the_hint(cx: &mut TestAppContext) {
    let (cx, _) = hint_window("Saved", cx);
    let bounds = cx
        .debug_bounds("hint-card")
        .expect("the hint card should be laid out");
    // The trailing bottom corner: inside the card's own padding, clear of
    // the copy button on the trailing edge's centre line.
    let corner = gpui::point(bounds.right() - px(6.0), bounds.bottom() - px(6.0));

    cx.simulate_click(corner, Modifiers::none());

    cx.background_executor.advance_clock(HINT_DISMISS_SETTLE);
    cx.run_until_parked();
    assert_eq!(
        mounted_hint_count(cx),
        0,
        "the card is the dismiss target, not just its message"
    );
}

/// A hint that outlives its autohide — a failed session fork — has no
/// pointer to wait for, so the keyboard has to reach the same dismissal the
/// card offers: Tab onto the layer, Escape.
#[gpui::test]
fn escape_dismisses_the_front_hint(cx: &mut TestAppContext) {
    let (cx, _) = hint_window("Saved", cx);
    cx.update(|window, cx| {
        window.blur(cx);
        window.focus_next(cx);
        let _ = window.draw(cx);
    });

    cx.simulate_keystrokes("escape");

    cx.background_executor.advance_clock(HINT_DISMISS_SETTLE);
    cx.run_until_parked();
    assert_eq!(
        mounted_hint_count(cx),
        0,
        "Escape dismisses the hint the keyboard is on"
    );
}

/// The new-session page offers both panels as icon toggles, lit by the
/// resolved answer rather than by "unset".
#[test]
fn the_new_session_page_shows_resolved_tool_answers() {
    let source = crate::app::app_source();
    let toggle = source
        .split_once("    fn render_session_tool_toggle(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Both capability toggles, and a way back"))
        .map(|(body, _)| body)
        .expect("the new-session tool toggle should remain inspectable");
    assert!(toggle.contains("cx.theme().success"));
    assert!(
        toggle.contains("new_session_tool_enabled(tool)"),
        "the icon has to be lit from the answer the session would be created with"
    );
    assert!(
        !toggle.contains("Switch::new"),
        "the toggle is the icon itself"
    );

    let toggles = source
        .split_once("    fn render_new_session_tool_toggles(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Applies every persisted per-Agent tool answer")
        })
        .map(|(body, _)| body)
        .expect("the toggle group should remain inspectable");
    assert!(toggles.contains("AgentBuiltinTool::Browser"));
    assert!(toggles.contains("AgentBuiltinTool::Computer"));
    assert!(toggles.contains("AgentBuiltinTool::Phone"));
    assert!(toggles.contains("new-session-tools-reset"));
    assert!(
        toggles.contains("self.new_session_tools.is_inherit()"),
        "the reset entry must only appear once the draft overrides the Agent"
    );

    // The group rides the bottom row, beside the workspace pickers, rather
    // than taking a row inside the prompt card.
    let page = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("the new-session panel should remain inspectable");
    assert!(page.contains("self.render_new_session_tool_toggles(cx)"));
    assert!(page.contains("let workspace_controls = v_flex()"));
    assert!(
        !page.contains("render_new_session_tool_row("),
        "the capability row must not come back into the prompt card"
    );

    let resolved = source
        .split_once("    fn new_session_tool_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_new_session_tool("))
        .map(|(body, _)| body)
        .expect("the resolved-answer helper should remain inspectable");
    assert!(
        resolved
            .contains("self.new_session_tools\n            .resolve(&self.ui_state.agent_tools"),
        "the switch has to show the answer the session would be created with, not an unset value"
    );

    // Turning a switch never mutates the Agent's defaults; only the reset
    // button clears the draft's overrides.
    let setter = source
        .split_once("    fn set_new_session_tool(")
        .and_then(|(_, tail)| tail.split_once("\n    fn reset_new_session_tools("))
        .map(|(body, _)| body)
        .expect("the draft setter should remain inspectable");
    assert!(!setter.contains("agent_tools"));
    assert!(!setter.contains("queue_ui_state"));
}

/// An existing session reports its tools and refuses to pretend they can
/// be flipped while it runs.
#[test]
fn a_session_capability_panel_reports_state_without_switches() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_session_capabilities_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_title_bar("))
        .map(|(body, _)| body)
        .expect("the session capability panel should remain inspectable");
    assert!(panel.contains("SessionToolChoice::Inherit"));
    assert!(panel.contains("localize") || panel.contains("locale::text"));
    assert!(
        !panel.contains("Switch::new"),
        "a running session cannot re-register tools, so the panel must not offer a switch"
    );
    // The panel is a state readout, not an essay: no "fixed at creation"
    // caption and no closing explanation block.
    assert!(!panel.contains("Fixed at creation"));
    assert!(!panel.contains("do not change mid-run"));
    assert!(!panel.contains("IconName::Info"));
    // The source line that identifies each row's provenance stays.
    assert!(panel.contains("Agent default") && panel.contains("This session"));
    // An unavailable panel is grey whatever the session recorded: the
    // icon, the dot and the label share one colour so nothing paints a
    // capability the Agent can never receive as if it were on.
    assert!(
        panel.contains("SessionToolAvailability::Unavailable(_) => (\n                        cx.theme().muted_foreground.opacity(0.55),"),
        "the unavailable row must take one grey for icon, dot and label"
    );
    assert!(
        !panel.contains("let state_color = if enabled {"),
        "the state colour must come from availability, not the recorded answer alone"
    );

    let states = source
        .split_once("    fn session_tool_states(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The pill beside a session title"))
        .map(|(body, _)| body)
        .expect("the session tool resolver should remain inspectable");
    assert!(
        states.contains(
            "session\n            .tools\n            .resolve(&self.ui_state.agent_tools"
        ),
        "the session's recorded answer must win over the Agent card"
    );
    assert!(
        states.contains(
            "self.tool_availability_for(\n                    session.agent_id.as_str(),\n                    tool,\n                    session.transport.is_terminal(),\n                )"
        ),
        "the pill must read the same delivery tables the new-session toggles use, \
         for the transport the session actually runs on"
    );

    // The reported bug: a panel the Agent can never receive was painted as
    // a green "on" by the pill while the new-session toggle showed it as
    // unavailable. Both now come from one availability answer.
    let helper = source
        .split_once("    fn tool_availability_for(")
        .and_then(|(_, tail)| tail.split_once("\n    /// One capability toggle"))
        .map(|(body, _)| body)
        .expect("the shared availability helper should remain inspectable");
    assert!(helper.contains("SessionToolAvailability::Unavailable"));
    assert!(helper.contains("NativeAgentFeature"));
    assert!(helper.contains("computer_tools_ready()"));
    assert!(
        helper.contains("terminal_tool_unavailable_reason(agent_id, tool)"),
        "a native terminal must apply its own MCP input table before the shared rules"
    );
    let toggle = source
        .split_once("    fn new_session_tool_availability(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Whether one panel can reach one Agent at all")
        })
        .map(|(body, _)| body)
        .expect("the new-session availability shim should remain inspectable");
    assert!(
        toggle.contains("self.tool_availability_for(agent_id.as_str(), tool, terminal)"),
        "the new-session toggle must not keep a second copy of the rules"
    );
    assert!(
        toggle.contains("effective_new_session_transport("),
        "the new-session toggle must follow the transport the draft will be created with"
    );
}

/// A native terminal offers a panel only when its CLI has an MCP input
/// Vibex can add to; pi's computer use needs only the environment.
#[test]
fn a_native_terminal_offers_panels_its_cli_can_receive() {
    for agent in [
        "claude",
        "codex",
        "codebuddy-code",
        "copilot",
        "opencode",
        "hermes",
        "cline",
    ] {
        for tool in AgentBuiltinTool::ALL {
            assert_eq!(
                terminal_tool_unavailable_reason(agent, tool),
                None,
                "{agent}"
            );
        }
    }
    for agent in ["cursor", "gemini", "grok", "kimi", "devin"] {
        for tool in AgentBuiltinTool::ALL {
            assert!(
                terminal_tool_unavailable_reason(agent, tool).is_some(),
                "{agent} has no MCP input in its terminal"
            );
        }
    }
    assert!(terminal_tool_unavailable_reason("pi", AgentBuiltinTool::Browser).is_some());
    assert_eq!(
        terminal_tool_unavailable_reason("pi", AgentBuiltinTool::Computer),
        None
    );
}

/// The sidebar shows green icons only while a session is actively driving
/// browser, computer, or phone control, and clears them once control ends.
/// Static capability configuration stays in the titlebar capability pill.
#[test]
fn the_sidebar_marks_only_active_session_controls() {
    let unavailable_enabled = SessionToolState {
        tool: AgentBuiltinTool::Computer,
        enabled: true,
        availability: SessionToolAvailability::Unavailable("disabled"),
    };
    let available_enabled = SessionToolState {
        tool: AgentBuiltinTool::Phone,
        enabled: true,
        availability: SessionToolAvailability::Available,
    };
    let available_disabled = SessionToolState {
        tool: AgentBuiltinTool::Browser,
        enabled: false,
        availability: SessionToolAvailability::Available,
    };
    assert!(!unavailable_enabled.is_active());
    assert!(available_enabled.is_active());
    assert!(!available_disabled.is_active());

    // Active control state tracks Browser, Computer, and Phone in canonical
    // order, clears turn-scoped controls (Browser + Computer) on turn end,
    // and keeps Phone until its exclusive lease is explicitly released.
    let mut controls = SessionActiveControls::default();
    assert!(controls.is_empty());
    assert!(controls.active_tools().is_empty());
    assert!(controls.set(AgentBuiltinTool::Phone, true));
    assert!(controls.set(AgentBuiltinTool::Browser, true));
    assert!(controls.set(AgentBuiltinTool::Computer, true));
    assert!(!controls.set(AgentBuiltinTool::Computer, true));
    assert_eq!(
        controls.active_tools(),
        vec![
            AgentBuiltinTool::Browser,
            AgentBuiltinTool::Computer,
            AgentBuiltinTool::Phone,
        ]
    );
    assert!(controls.clear_turn_scoped());
    assert!(!controls.clear_turn_scoped());
    assert_eq!(controls.active_tools(), vec![AgentBuiltinTool::Phone]);
    assert!(controls.set(AgentBuiltinTool::Phone, false));
    assert!(controls.is_empty());

    // Turn-scoped controls may only stay lit while an ACP session is
    // Running/NeedsInput or while a terminal session is open and not
    // Idle/Failed.
    let mut acp_session = child_agent_session(&VibexSessionId::new(), AgentSessionState::Running);
    assert!(session_can_hold_turn_scoped_control(
        &acp_session,
        AgentSessionState::Running
    ));
    assert!(session_can_hold_turn_scoped_control(
        &acp_session,
        AgentSessionState::NeedsInput
    ));
    acp_session.state = AgentSessionState::Idle;
    assert!(!session_can_hold_turn_scoped_control(
        &acp_session,
        AgentSessionState::Idle
    ));
    assert!(!session_can_hold_turn_scoped_control(
        &acp_session,
        AgentSessionState::Error
    ));

    let mut terminal_session = child_agent_session(&VibexSessionId::new(), AgentSessionState::Idle);
    terminal_session.transport = vibex_core::SessionTransport::Terminal;
    terminal_session.terminal = Some(Box::new(vibex_core::TerminalSessionFacts {
        activity: vibex_core::TerminalActivity::Working,
        ..Default::default()
    }));
    assert!(session_can_hold_turn_scoped_control(
        &terminal_session,
        AgentSessionState::Running
    ));
    terminal_session.terminal.as_mut().unwrap().activity = vibex_core::TerminalActivity::Unknown;
    assert!(session_can_hold_turn_scoped_control(
        &terminal_session,
        AgentSessionState::Idle
    ));
    terminal_session.terminal.as_mut().unwrap().activity = vibex_core::TerminalActivity::Idle;
    assert!(!session_can_hold_turn_scoped_control(
        &terminal_session,
        AgentSessionState::Idle
    ));

    assert_eq!(
        sidebar_active_control_icon_path(AgentBuiltinTool::Browser),
        "icons/vibex/globe.svg"
    );
    assert_eq!(
        sidebar_active_control_icon_path(AgentBuiltinTool::Computer),
        "icons/vibex/monitor.svg"
    );
    assert_eq!(
        sidebar_active_control_icon_path(AgentBuiltinTool::Phone),
        "icons/vibex/smartphone.svg"
    );

    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_panel("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    assert!(
        sidebar.contains("render_sidebar_active_control_marks"),
        "root sidebar rows must render live active-control marks"
    );
    assert!(
        !sidebar.contains("SessionToolChoice::Inherit"),
        "sidebar rows must not render static tool-default override icons"
    );

    let delegated = source
        .split_once("    fn render_delegated_session_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("delegated row renderer should remain inspectable");
    assert!(
        delegated.contains("render_sidebar_active_control_marks"),
        "delegated sidebar rows must render live active-control marks"
    );

    let pill = source
        .split_once("    fn render_session_capability_pill(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The read-only panel behind"))
        .map(|(body, _)| body)
        .expect("session capability pill should remain inspectable");
    assert!(
        pill.contains(".filter(|state| state.is_active())"),
        "capability pill tooltip summary must exclude unavailable tools"
    );
}

/// A kit `Notification` is a sealed card: it paints the message as text no
/// selection layer can reach, offers no way to copy that text, and carries a
/// close button the hint layer does not want. Every hint therefore has to be
/// built through `hint_notification`, which renders the workbench's own card
/// — message, copy button, and a click anywhere else to dismiss.
#[test]
fn every_light_hint_is_built_on_the_workbench_card() {
    // This test names the constructors it rejects, so only the production
    // region of each file is inspected.
    let production = |source: &'static str| {
        source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map_or(source, |(head, _)| head)
    };
    for (path, source) in [
        ("app.rs", crate::app::app_source()),
        ("code_workbench.rs", include_str!("../../code_workbench.rs")),
        ("management.rs", include_str!("../../management.rs")),
        (
            "local_history_import.rs",
            include_str!("../../local_history_import.rs"),
        ),
        (
            "remote_access_pairing.rs",
            include_str!("../../remote_access_pairing.rs"),
        ),
    ] {
        let source = production(source);
        for tone in ["info", "success", "warning", "error"] {
            let constructor = format!("Notification::{tone}(");
            assert!(
                !source.contains(&constructor),
                "{path} builds a hint with {constructor}; build it with hint_notification so it gets the workbench's card"
            );
        }
        assert!(
            !source.contains("Notification::"),
            "{path} builds a hint on the kit's notification card; build it with hint_notification"
        );
    }
}

#[test]
fn persistence_notes_use_top_light_notifications_instead_of_a_page_banner() {
    let source = crate::app::app_source();
    let presenter = source
        .split_once("    fn present_persistence_note(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("persistence note presenter should remain inspectable");
    assert!(presenter.contains("self.persistence_note.take()"));
    assert!(presenter.contains("hint_notification("));
    assert!(presenter.contains("NotificationType::Info"));
    assert!(presenter.contains("locale::localize_ui_message(&note)"));
    assert!(presenter.contains(".id::<PersistenceNotification>()"));
    assert!(presenter.contains(".autohide(true)"));
    assert!(presenter.contains("hint_layer::push("));
    assert!(presenter.contains("Anchor::TopCenter"));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(render.contains("self.present_persistence_note(window, cx);"));
    assert!(!render.contains(".when_some(self.persistence_note.clone()"));
}

/// A failed registry write is a result of the action that triggered it, so
/// it is announced by the notification layer rather than by a strip pinned
/// inside the runtime manager panel.
#[test]
fn runtime_registry_failures_use_top_light_notifications_instead_of_a_panel_strip() {
    let source = crate::app::app_source();
    let presenter = source
        .split_once("    fn present_runtime_registry_error(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("runtime registry presenter should remain inspectable");
    assert!(presenter.contains("self.runtime_registry_error.take()"));
    assert!(presenter.contains("hint_notification("));
    assert!(presenter.contains("NotificationType::Error"));
    assert!(presenter.contains("locale::localize_ui_message(&error)"));
    assert!(presenter.contains(".id::<RuntimeRegistryNotification>()"));
    assert!(presenter.contains(".autohide(true)"));
    assert!(presenter.contains("hint_layer::push("));
    assert!(presenter.contains("Anchor::TopCenter"));

    // This test names the strip it rejects, so only the production region of
    // the file is inspected.
    let production = source
        .split_once("\n#[cfg(test)]\nmod tests {")
        .map_or(source, |(head, _)| head);
    assert!(!production.contains("runtime_registry_error_strip"));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(render.contains("self.present_runtime_registry_error(window, cx);"));
    assert!(!render.contains(".when_some(self.runtime_registry_error.clone()"));
}

/// A failed runtime action is a result of the action that triggered it, so
/// it is announced by the notification layer instead of by the manager's
/// note line under the instance list.
#[test]
fn runtime_note_failures_use_top_light_notifications_instead_of_a_panel_note() {
    let source = crate::app::app_source();
    let presenter = source
        .split_once("    fn present_runtime_note_error(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("runtime note presenter should remain inspectable");
    assert!(presenter.contains("self.runtime_note_error.take()"));
    assert!(
        presenter.contains("self.runtime_note = None;"),
        "the failed action's progress line must not outlive its result"
    );
    assert!(presenter.contains("hint_notification("));
    assert!(presenter.contains("NotificationType::Error"));
    assert!(presenter.contains("locale::localize_ui_message(&error)"));
    assert!(presenter.contains(".id::<RuntimeNoteErrorNotification>()"));
    assert!(presenter.contains(".autohide(true)"));
    assert!(presenter.contains("hint_layer::push("));
    assert!(presenter.contains("Anchor::TopCenter"));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(render.contains("self.present_runtime_note_error(window, cx);"));

    let list = source
        .split_once("    fn build_runtime_manager_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_runtime_detail_snapshot("))
        .map(|(body, _)| body)
        .expect("runtime manager snapshot should remain inspectable");
    assert!(list.contains("self.runtime_note.clone()"));
    assert!(
        !list.contains("self.runtime_note_error"),
        "a failure must not be painted under the instance list"
    );

    let connect_failure = source
        .split_once("    fn finish_runtime_connect_failure(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Attaches the workbench"))
        .map(|(body, _)| body)
        .expect("runtime connect failure handling should remain inspectable");
    assert!(connect_failure.contains("self.runtime_note_error = Some(message.clone());"));
    assert!(!connect_failure.contains("self.runtime_note = Some(message"));
}

/// A live-event gap is a repaired moment, so it is announced once by the
/// notification layer and never parked in the manager's note line.
///
/// The note line only exists while the manager is open, so a gap written
/// there was invisible at the moment it happened and then still on screen
/// the next time the panel was opened — long after the re-read had made the
/// transcript whole. The hint says the same thing at the moment it is true,
/// and hides itself.
#[test]
fn live_stream_gaps_use_top_light_notifications_instead_of_the_runtime_note() {
    let source = crate::app::app_source();
    let lagged = source
        .split_once("            DesktopEvent::Lagged {")
        .and_then(|(_, tail)| tail.split_once("if refetch.timeline {"))
        .map(|(body, _)| body)
        .expect("the lagged branch should remain inspectable");
    assert!(
        lagged.contains("self.live_stream_lagged = Some(LiveStreamLagged { skipped });"),
        "a gap is queued for the hint layer"
    );
    assert!(
        !lagged.contains("self.runtime_note"),
        "a gap must not outlive the repair in the manager's note line"
    );

    let presenter = source
        .split_once("    fn present_live_stream_lagged(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("the lagged presenter should remain inspectable");
    assert!(presenter.contains("self.live_stream_lagged.take()"));
    assert!(presenter.contains("live_stream_lagged_message("));
    assert!(presenter.contains("NotificationType::Info"));
    assert!(presenter.contains(".id::<LiveStreamLaggedNotification>()"));
    assert!(presenter.contains(".autohide(true)"));
    assert!(presenter.contains("hint_layer::push("));
    assert!(presenter.contains("Anchor::TopCenter"));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(render.contains("self.present_live_stream_lagged(window, cx);"));
}
