use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::sync::{Mutex, mpsc as sync_mpsc};
use vibex_backend::{
    BackendCapabilitySnapshot, BackendEventSubscription, BackendFuture, DisconnectedBackend,
};
use vibex_core::*;
use vibex_db::{
    GroupPresentationRepository, SessionOwnershipRepository, SessionRepository,
    WorkspaceRepository, open_database,
};

enum Observed {
    Message(Box<HumanAgentMessageRequest>),
    Permission(ResolvePermissionRequest),
    Timeline(VibexSessionId),
    Delegation(MutationRequest<HumanDelegationRequest>),
}

struct TeamAgent {
    sessions: BTreeMap<String, AgentSession>,
    observed: sync_mpsc::Sender<Observed>,
    received: Mutex<Vec<HumanAgentMessageRequest>>,
}

fn selection(model: &str) -> SessionRuntimeSelection {
    SessionRuntimeSelection::provider(
        AgentId::parse("codex").unwrap(),
        ProviderProfileId::parse("provider_test").unwrap(),
        model,
    )
}

fn selection_state(model: &str) -> AgentSessionRuntimeSelectionState {
    AgentSessionRuntimeSelectionState {
        desired: selection(model),
        effective: selection(model),
        status: SessionRuntimeSelectionStatus::Ready,
        session_revision: 1,
        selection_revision: 1,
        current_binding_id: None,
        activation_generation: 1,
        pending_switch_id: None,
        actionable_error: None,
    }
}

macro_rules! offline_methods {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $result:ty;)*) => {$ (
        fn $name(&self, $($arg: $ty),*) -> BackendFuture<'_, $result> {
            Box::pin(async { Err(BackendError::offline("test_offline", "Not used by this fixture")) })
        }
    )*};
}

impl vibex_backend::AgentBackend for TeamAgent {
    fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
        Err(BackendError::offline("test_offline", "No event stream"))
    }
    fn open_session(&self, id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
        let session = self.sessions.get(id.as_str()).cloned();
        Box::pin(async move {
            session
                .ok_or_else(|| BackendError::failed("session_not_found", "Missing fixture session"))
        })
    }
    fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
        let _ = self
            .observed
            .send(Observed::Timeline(request.session_id.clone()));
        Box::pin(async move {
            Ok(TimelinePage {
                session_id: request.session_id,
                items: Vec::new(),
                start_sequence: None,
                end_sequence: None,
                has_older: false,
                has_newer: false,
                starts_at_turn_start: true,
                leading_turn_start: None,
                omitted: None,
            })
        })
    }
    fn runtime_selection(
        &self,
        _: VibexSessionId,
    ) -> BackendFuture<'_, AgentSessionRuntimeSelectionState> {
        Box::pin(async { Ok(selection_state("worker-model")) })
    }
    fn send_message_with_mentions(
        &self,
        request: MutationRequest<HumanAgentMessageRequest>,
    ) -> BackendFuture<'_, Vec<TimelineItem>> {
        self.received.lock().unwrap().push(request.payload.clone());
        let _ = self
            .observed
            .send(Observed::Message(Box::new(request.payload)));
        Box::pin(async { Ok(Vec::new()) })
    }
    fn resolve_permission(
        &self,
        request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        let _ = self.observed.send(Observed::Permission(request.payload));
        Box::pin(async {
            Err(BackendError::offline(
                "test_offline",
                "Permission was captured",
            ))
        })
    }
    fn delegate_session(
        &self,
        request: MutationRequest<HumanDelegationRequest>,
    ) -> BackendFuture<'_, HumanDelegationResult> {
        let _ = self.observed.send(Observed::Delegation(request));
        Box::pin(async { Err(BackendError::offline("test_retry", "Retry this request")) })
    }
    offline_methods! {
        list_sessions(_archived: bool) -> Vec<AgentSession>;
        create_session(_request: MutationRequest<CreateAgentSessionRequest>) -> AgentSession;
        send_message(_request: MutationRequest<SendAgentMessageRequest>) -> Vec<TimelineItem>;
        continue_turn(_request: MutationRequest<ContinueAgentTurnRequest>) -> Vec<TimelineItem>;
        interrupt(_request: MutationRequest<VibexSessionId>) -> bool;
        resolve_elicitation(_request: MutationRequest<ResolveElicitationRequest>) -> TimelineItem;
        replace_user_message(_request: MutationRequest<ReplaceUserMessagePayload>) -> Vec<TimelineItem>;
        rename_session(_request: MutationRequest<RenameAgentSessionRequest>) -> AgentSession;
        archive_session(_request: MutationRequest<VibexSessionId>) -> ();
        unarchive_session(_request: MutationRequest<VibexSessionId>) -> AgentSession;
        delete_session(_request: MutationRequest<VibexSessionId>) -> ();
        list_runtime_options() -> SessionRuntimeOptionCatalog;
        probe_agent_runtime_options(_request: MutationRequest<AgentRuntimeOptionProbeRequest>) -> AgentRuntimeOptionProbeResult;
        ensure_default_agent_auth_context(_request: MutationRequest<AgentId>) -> AgentAuthContext;
        refresh_agent_auth_methods(_request: MutationRequest<AgentId>) -> AgentAuthCatalog;
        set_desired_runtime(_request: MutationRequest<SetDesiredAgentSessionRuntimeRequest>) -> AgentSessionRuntimeSelectionState;
        cancel_runtime_switch(_request: MutationRequest<CancelAgentSessionRuntimeSwitchRequest>) -> AgentSessionRuntimeSelectionState;
    }
}

struct TeamSidebarHost {
    workbench: Entity<VibexWorkbench>,
    _subscription: Subscription,
}

impl Render for TeamSidebarHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_80()
            .h_full()
            .child(self.workbench.update(cx, |workbench, cx| {
                workbench.render_agent_sidebar(window, cx)
            }))
    }
}

/// The workbench column on its own, for tests that assert what a session
/// group pane paints.
struct TeamColumnHost {
    workbench: Entity<VibexWorkbench>,
    _subscription: Subscription,
}

impl Render for TeamColumnHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            self.workbench
                .update(cx, |workbench, cx| workbench.render_column_page(cx)),
        )
    }
}

fn session(index: usize) -> AgentSession {
    AgentSession {
        id: VibexSessionId::parse(format!("session_team_{index}")).unwrap(),
        title: format!("Session {index}"),
        project_id: ProjectId::parse("project_team").unwrap(),
        workspace_id: WorkspaceId::parse("workspace_team").unwrap(),
        workspace_root: "/team-test".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: index as i64,
        updated_at_ms: index as i64,
        last_message_at_ms: index as i64,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    }
}

fn terminal_session(index: usize) -> AgentSession {
    let mut session = session(index);
    session.transport = SessionTransport::Terminal;
    session.terminal = Some(Box::new(TerminalSessionFacts {
        terminal_id: Some(TerminalId::parse(format!("terminal_{index}")).unwrap()),
        activity: TerminalActivity::Idle,
        source: TerminalActivitySource::Hook,
        observed_at_ms: 1,
        ..Default::default()
    }));
    session
}

fn node(index: usize, parent: Option<usize>, children: usize) -> SessionTreeNode {
    SessionTreeNode {
        session_ref: VibexUseRef::session(&session(index).id),
        parent_session_ref: parent.map(|id| VibexUseRef::session(&session(id).id)),
        title: format!("Session {index}"),
        agent_id: Some(session(index).agent_id),
        agent_label: Some("Codex".into()),
        task_ref: None,
        task_title: None,
        task_phase: None,
        completion_policy: None,
        child_count: children,
        has_more_children: false,
        blocked_on: None,
        active_descendants: 0,
        blocked_descendants: 0,
        current_task_ref: None,
        updated_at_ms: 1,
    }
}

fn fixture(
    cx: &mut TestAppContext,
    count: usize,
) -> (
    Entity<VibexWorkbench>,
    &mut VisualTestContext,
    sync_mpsc::Receiver<Observed>,
) {
    // Production Backend calls complete on Tokio's executor.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        cx.set_reduce_motion(true);
    });
    let (sender, receiver) = sync_mpsc::channel();
    let agent = Arc::new(TeamAgent {
        sessions: (0..count)
            .map(|index| {
                let session = session(index);
                (session.id.to_string(), session)
            })
            .collect(),
        observed: sender,
        received: Mutex::new(Vec::new()),
    });
    let offline = Arc::new(DisconnectedBackend);
    let facade = BackendFacade::new(
        BackendCapabilitySnapshot::disconnected_v1(),
        agent,
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    );
    let mut workbench = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = VibexWorkbench::with_initial_state(
                None,
                DesktopUiStateV1::default(),
                None,
                window,
                cx,
            );
            view.backend = Some(facade);
            view.sessions = vec![session(0)];
            view.sessions_loaded = true;
            view.selected_session_id = Some(session(0).id);
            view.workspaces = vec![(
                ProjectRecord {
                    id: session(0).project_id,
                    name: "Team project".into(),
                    root_path: "/team-test".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                },
                WorkspaceRecord {
                    id: session(0).workspace_id,
                    project_id: session(0).project_id,
                    root_path: "/team-test".into(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                },
            )];
            for index in 1..count {
                view.delegated_sessions
                    .insert(session(index).id.to_string(), session(index));
            }
            view.borrow_session_view(&session(0).id);
            view.runtime_selection = Some(selection_state("root-model"));
            view
        });
        workbench = Some(view.clone());
        let host = cx.new(|cx| TeamSidebarHost {
            _subscription: cx.observe(&view, |_, _, cx| cx.notify()),
            workbench: view,
        });
        Root::new(host, window, cx)
    });
    (workbench.unwrap(), cx, receiver)
}

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

/// Puts the pointer on a row so the branch toggle it keeps hidden is painted.
///
/// A session row reveals its disclosure instead of parking it at the left edge,
/// and an unpainted element takes no hit box: the click that follows only lands
/// once the row it belongs to is hovered and the frame has been drawn again.
fn reveal_branch_toggle(cx: &mut VisualTestContext, point: gpui::Point<gpui::Pixels>) {
    cx.update(|window, cx| {
        window.simulate_mouse_move(point, cx);
        let _ = window.draw(cx);
    });
}

/// Sends the mouse-down/up pair a double click on a row produces.
///
/// The platform counts the clicks; the test states the count outright so the
/// gesture does not depend on how fast the harness delivers two clicks.
fn double_click(cx: &mut VisualTestContext, point: gpui::Point<gpui::Pixels>) {
    cx.simulate_event(gpui::MouseDownEvent {
        position: point,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        position: point,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 2,
    });
}

fn group(workbench: &mut VibexWorkbench, count: usize) {
    let members: Vec<_> = (0..count)
        .map(|index| session(index).id.to_string())
        .collect();
    let workspaces = members
        .iter()
        .map(|id| (id.clone(), "workspace_team".into()))
        .collect();
    assert!(workbench.ui_state.sidebar.organization.create_group(
        "team",
        "Team",
        "project_team",
        "workspace_team",
        &members,
        &workspaces,
        None
    ));
}

async fn attach_team_runtime(
    workbench: &Entity<VibexWorkbench>,
    cx: &mut VisualTestContext,
) -> (Arc<DesktopRuntime>, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().to_path_buf();
    let runtime = cx
        .update(|_, cx| {
            gpui_tokio::Tokio::spawn(cx, async move {
                DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home_path))
                    .await
                    .unwrap()
            })
        })
        .await
        .unwrap();
    let conn = open_database(&runtime.config().database_path).unwrap();
    let (project, workspace) = WorkspaceRepository::ensure(
        &conn,
        home.path().join("workspace"),
        WorkspaceMode::CurrentCheckout,
    )
    .unwrap();
    workbench.update(cx, |workbench, _| {
        workbench.runtime = Some(runtime.clone());
        workbench.workspaces = vec![(project.clone(), workspace.clone())];
        for session in workbench
            .sessions
            .iter_mut()
            .chain(workbench.delegated_sessions.values_mut())
        {
            session.project_id = project.id.clone();
            session.workspace_id = workspace.id.clone();
            session.workspace_root = workspace.root_path.clone();
            SessionRepository::insert(&conn, session).unwrap();
        }
    });
    (runtime, home)
}

fn queued_worker_message() -> ComposerQueueMessage {
    ComposerQueueMessage {
        id: 1,
        session_id: session(1).id,
        desired_runtime: selection("worker-model"),
        text: "Ask @Lead".into(),
        attachments: Vec::new(),
        command_invocation: None,
        scheduled_at_ms: Some(i64::MAX),
        mentions: vec![VibexUseMention::session(&session(0).id, Some("@Lead"))],
        dispatch_key: mint_composer_queue_dispatch_key(),
    }
}

/// One message for a pre-send-queue test: an ordinary entry unless `at_ms` gives
/// it a deadline.
fn head_queue_message(
    id: u64,
    session_id: &VibexSessionId,
    at_ms: Option<i64>,
) -> ComposerQueueMessage {
    ComposerQueueMessage {
        id,
        session_id: session_id.clone(),
        desired_runtime: selection("root-model"),
        text: format!("queued message {id}"),
        attachments: Vec::new(),
        command_invocation: None,
        scheduled_at_ms: at_ms,
        mentions: Vec::new(),
        dispatch_key: mint_composer_queue_dispatch_key(),
    }
}

/// The queue hands over its head as soon as the session in front of it is
/// settled — for a due schedule and for a message the reader moved ahead of one
/// alike — while a turn that still occupies a session holds it back.
#[gpui::test]
fn the_pre_send_queue_sends_its_head_when_the_session_is_settled(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let now = unix_timestamp_ms();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            // The last turn ended normally and no turn is in flight.
            workbench.cache_auto_continue_turn_status(
                &session_id,
                session(0).updated_at_ms,
                Some(true),
                cx,
            );
            workbench.composer_queue = vec![
                head_queue_message(1, &session_id, Some(now - 1_000)),
                head_queue_message(2, &session_id, Some(now + 60_000)),
            ];
            // The due head leaves the queue even though a schedule waits behind
            // it.
            assert!(workbench.maybe_dispatch_next_composer_queue_message(
                None,
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            ));
            assert_eq!(workbench.composer_queue.len(), 1);
            assert_eq!(workbench.composer_queue[0].id, 2);
        });
    });
}

/// The schedule clock is armed inside a window, and the workbench outlives that
/// window when the reader closes it to the tray. The clock must not stop for
/// good there: reopening the window has to arm it again and release whatever
/// fell due while no window could take the send.
#[gpui::test]
fn a_schedule_survives_a_window_closed_to_the_tray(cx: &mut TestAppContext) {
    fn open_workbench_window(
        cx: &mut TestAppContext,
        workbench: &Entity<VibexWorkbench>,
    ) -> VisualTestContext {
        let workbench = workbench.clone();
        let window = cx.open_window(gpui::size(px(1_280.0), px(800.0)), move |window, cx| {
            Root::new(workbench, window, cx)
        });
        let handle: AnyWindowHandle = window.into();
        VisualTestContext::from_window(handle, cx)
    }

    let (workbench, cx, receiver) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.composer_queue = vec![head_queue_message(
                1,
                &session_id,
                Some(unix_timestamp_ms() - 1_000),
            )];
            workbench.start_message_schedule_timer(window, cx);
        });
    });
    assert!(workbench.read_with(&cx.cx, |workbench, _| {
        workbench.message_schedule_task.is_some()
    }));

    // Close the window the clock was armed in. The tray keeps the workbench
    // alive, but the entity no longer has a window to update in.
    cx.update(|window, _| window.remove_window());
    cx.cx.run_until_parked();
    // A tick runs with no window and cannot dispatch. It must not leave the
    // clock pointing at a task that has already stopped.
    cx.background_executor.advance_clock(Duration::from_secs(2));
    cx.cx.run_until_parked();
    assert!(
        workbench.read_with(&cx.cx, |workbench, _| workbench
            .message_schedule_task
            .is_none()),
        "a tick with no window must release the clock it cannot run"
    );

    // Reopen the window, the way the tray's own "Open Vibex" item does.
    let mut reopened = open_workbench_window(&mut cx.cx, &workbench);
    reopened.update(|window, cx| {
        workbench.update(cx, |workbench, cx| workbench.bind_to_window(window, cx));
    });
    for _ in 0..3 {
        reopened.cx.run_until_parked();
        reopened
            .cx
            .background_executor
            .advance_clock(Duration::from_secs(1));
        reopened.cx.run_until_parked();
    }

    assert!(
        workbench.read_with(&reopened, |workbench, _| workbench
            .composer_queue
            .is_empty()),
        "the due message left the queue once the window came back"
    );
    assert!(matches!(
        receiver.recv_timeout(Duration::from_secs(1)),
        Ok(Observed::Message(_))
    ));
}

/// The turn a dispatch handed over is what holds the queue: while it occupies
/// the session nothing behind it leaves, and a settled session releases it
/// instead of waiting on an asynchronous completion verdict.
#[gpui::test]
fn a_settled_session_releases_the_pre_send_queue_fence(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let now = unix_timestamp_ms();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            workbench.composer_queue = vec![head_queue_message(1, &session_id, Some(now - 1_000))];
            workbench.composer_queue_dispatch_fences.insert(
                session_id.as_str().to_string(),
                ComposerQueueDispatchFence {
                    session_id: session_id.clone(),
                    message_id: 99,
                    awaits_turn: true,
                },
            );
            workbench.set_session_turn_pending(&session_id, true);
            assert!(!workbench.maybe_dispatch_next_composer_queue_message(
                None,
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            ));
            assert_eq!(workbench.composer_queue.len(), 1);

            // The turn is over. The settled session releases the fence, so the
            // due schedule fires even though nothing probed its outcome.
            workbench.set_session_turn_pending(&session_id, false);
            assert!(workbench.maybe_dispatch_next_composer_queue_message(
                None,
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            ));
            assert!(workbench.composer_queue.is_empty());
        });
    });
}

/// A due schedule is not held by a turn another session's queued message
/// started.
///
/// The dispatch fence keeps one session's queue one message at a time behind
/// the turn that session's last hand-over started. A schedule is a promise
/// about a moment, though, and an Agent still working in another session has no
/// claim on that moment — the fence is keyed by session precisely so one
/// unrelated long-running turn cannot hold a due message until the reader sends
/// it by hand.
#[gpui::test]
fn a_due_schedule_is_not_held_by_another_sessions_turn(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    let now = unix_timestamp_ms();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            // The message that last left the queue belongs to another session,
            // whose turn is still occupying it.
            workbench.sessions[0].state = AgentSessionState::Running;
            workbench.composer_queue_dispatch_fences.insert(
                session(0).id.as_str().to_string(),
                ComposerQueueDispatchFence {
                    session_id: session(0).id,
                    message_id: 99,
                    awaits_turn: true,
                },
            );
            workbench.composer_queue =
                vec![head_queue_message(1, &session(1).id, Some(now - 1_000))];
            assert!(
                workbench.composer_queue_fence_blocks(&session(0).id),
                "the fixture's other session is still running"
            );
            assert!(
                !workbench.composer_queue_fence_blocks(&session(1).id),
                "a fence belongs to the session it was handed over from"
            );

            assert!(
                workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "the due schedule leaves even though the other session's turn runs"
            );
            assert!(workbench.composer_queue.is_empty());
        });
    });
}

/// A dispatch whose submission never reached the provider releases its turn
/// flag.
///
/// The optimistic flag is normally answered by an authoritative snapshot the
/// authority wrote after the dispatch. A submission that failed or was
/// cancelled before `dispatched_at_ms` writes no such snapshot — the turn never
/// started — so the flag used to outlive the message it spoke for and hold that
/// session's queue forever. This is the "message was not sent" row that froze
/// the composer.
#[gpui::test]
fn an_unadmitted_submission_releases_the_turn_flag_it_armed(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            workbench.set_session_turn_pending(&session_id, true);
            assert!(workbench.session_turn_pending(&session_id));

            let mut unadmitted = BTreeSet::new();
            unadmitted.insert(session_id.as_str().to_string());
            workbench.release_unadmitted_turn_flags(&unadmitted);

            assert!(
                !workbench.session_turn_pending(&session_id),
                "a submission that never dispatched cannot keep claiming a turn"
            );
            let _ = (window, cx);
        });
    });
}

/// An unsent message's row can be recovered instead of only dismissed.
///
/// The durable submission is terminal, so nothing will ever deliver the text
/// the optimistic row still holds. Retrying hands it back to the composer;
/// discarding takes it off the timeline. A row that only said "not sent" left
/// the reader with neither.
#[gpui::test]
fn an_unsent_message_can_be_recovered_or_discarded(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            let install = |workbench: &mut VibexWorkbench, key: &str, text: &str| {
                workbench.install_optimistic_user_message(OptimisticUserMessage {
                    mentions: Vec::new(),
                    session_id: session_id.clone(),
                    message_idempotency_key: Some(key.to_string()),
                    item_id: TimelineItemId::new(),
                    after_sequence: 0,
                    submitted_at_ms: unix_timestamp_ms(),
                    text: text.to_string(),
                    attachments: Vec::new(),
                    provenance: vibex_core::MessageProvenance::HumanInput,
                });
            };

            // Discard: the row and the status both go.
            install(workbench, "submission-discard", "discard me");
            workbench.discard_failed_submission(&session_id, "submission-discard".to_string(), cx);
            assert!(
                !workbench
                    .optimistic_user_messages
                    .contains_key(session_id.as_str()),
                "discarding must remove the row it dismisses"
            );

            // Retry: the text comes back as the composer's draft.
            install(workbench, "submission-retry", "recover me");
            workbench.requeue_failed_submission(&session_id, "submission-retry", window, cx);
            assert!(
                !workbench
                    .optimistic_user_messages
                    .contains_key(session_id.as_str()),
                "the failed row is replaced by the composer draft"
            );
            let input = workbench.ensure_composer_input(window, cx);
            assert_eq!(input.read(cx).value(), "recover me");
        });
    });
}

/// An unsent message's row is dismissed for good.
///
/// The row used to be gated on `Cancelled`, so the far more common outcome — a
/// message the authority refused to send — was painted with a spinner and
/// without a close button. It now belongs to the terminal outcomes, and closing
/// it also releases the poll locator: a terminal submission has nothing left to
/// observe, and re-reading it every half second put the closed row back.
#[gpui::test]
fn a_failed_submission_row_is_terminal_and_stops_being_polled(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            let mut state = MessageSubmissionState {
                submission_id: MessageSubmissionId::new(),
                session_id: session_id.clone(),
                message_idempotency_key: "submission-terminal".to_string(),
                submission_sequence: 1,
                desired_runtime: selection("root-model"),
                required_switch_id: None,
                status: MessageSubmissionStatus::Failed,
                user_message_timeline_item_id: None,
                error_code: Some("message_submission_runtime_changed_after_commit".to_string()),
                error_detail_redacted: Some("required runtime is no longer effective".to_string()),
                created_at_ms: 1,
                updated_at_ms: 2,
                dispatched_at_ms: None,
            };
            workbench
                .composer_submission_locators
                .push(ComposerSubmissionLocator {
                    session_id: session_id.clone(),
                    message_idempotency_key: state.message_idempotency_key.clone(),
                });
            assert!(
                composer_submission_row_is_terminal(state.status),
                "a refused send is a finished outcome, not a spinner"
            );

            // The first poll read both records the message and settles the row.
            workbench.apply_submission_states(vec![state.clone()], window, cx);
            assert!(
                workbench.composer_submission_locators.is_empty(),
                "a terminal submission must stop being polled"
            );
            assert_eq!(workbench.composer_submission_states, vec![state.clone()]);

            // Closing the row takes it out of the composer and keeps it gone.
            workbench.dismiss_submission_status(state.message_idempotency_key.clone(), cx);
            assert!(workbench.composer_submission_states.is_empty());
            workbench.apply_submission_states(Vec::new(), window, cx);
            assert!(
                workbench.composer_submission_states.is_empty(),
                "a dismissed terminal row must not come back on the next tick"
            );

            // A cancelled submission is still terminal, and an in-flight one
            // still shows the spinner the reader is waiting on.
            state.status = MessageSubmissionStatus::Cancelled;
            assert!(composer_submission_row_is_terminal(state.status));
            state.status = MessageSubmissionStatus::AwaitingRuntime;
            assert!(!composer_submission_row_is_terminal(state.status));
        });
    });
}

/// A second send does not overwrite the refused message before it.
///
/// The optimistic store held one row per session, so sending again replaced the
/// refused message's projection. The failed submission never writes a
/// `user_message` item, so that projection was the message's only copy: it left
/// the timeline, the composer, and every retry path at once.
#[gpui::test]
fn a_second_send_keeps_the_refused_message_it_follows(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            let install = |workbench: &mut VibexWorkbench, key: &str, text: &str, at: i64| {
                workbench.install_optimistic_user_message(OptimisticUserMessage {
                    mentions: Vec::new(),
                    session_id: session_id.clone(),
                    message_idempotency_key: Some(key.to_string()),
                    item_id: TimelineItemId::new(),
                    after_sequence: 0,
                    submitted_at_ms: at,
                    text: text.to_string(),
                    attachments: Vec::new(),
                    provenance: vibex_core::MessageProvenance::HumanInput,
                });
            };
            install(workbench, "submission-refused", "the draft I typed", 10);
            install(workbench, "submission-next", "and then another", 20);

            let rows = workbench
                .optimistic_user_messages
                .get(session_id.as_str())
                .expect("both unsent rows are still held");
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].text, "the draft I typed");
            assert_eq!(rows[1].text, "and then another");

            // Retrying the refused one recovers its own text, not the newest.
            workbench.requeue_failed_submission(&session_id, "submission-refused", window, cx);
            let input = workbench.ensure_composer_input(window, cx);
            assert_eq!(input.read(cx).value(), "the draft I typed");
            let rows = workbench
                .optimistic_user_messages
                .get(session_id.as_str())
                .expect("the newer send is untouched");
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].message_idempotency_key.as_deref(),
                Some("submission-next")
            );
        });
    });
}

/// Moving a message in front of a schedule makes it the head, and a session
/// that is already settled sends it without waiting for the deadline that used
/// to stand in front of it.
#[gpui::test]
fn moving_a_message_in_front_of_a_schedule_sends_it(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let now = unix_timestamp_ms();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            workbench.cache_auto_continue_turn_status(
                &session_id,
                session(0).updated_at_ms,
                Some(true),
                cx,
            );
            workbench.composer_queue = vec![
                head_queue_message(1, &session_id, Some(now + 3_600_000)),
                head_queue_message(2, &session_id, None),
            ];
            workbench.move_composer_queue_message_relative(2, 1, false, window, cx);
            assert_eq!(workbench.composer_queue.len(), 1);
            assert_eq!(workbench.composer_queue[0].id, 1);
        });
    });
}

/// A settled session's head leaves when no completion verdict can be obtained
/// at all.
///
/// The probe's budget for the revision is spent, so no answer is on its way and
/// none can be asked for again. The settled session is then the best evidence
/// the queue has, and the head must actually leave the queue — not be handed
/// back by the submission path after the dispatcher already reported it gone.
#[gpui::test]
fn the_queue_hands_over_its_head_when_no_verdict_can_be_obtained(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.auto_continue_probe_attempts.insert(
                session_id.to_string(),
                AutoContinueProbeAttempt {
                    session_updated_at_ms: session(0).updated_at_ms,
                    attempted_at: Instant::now() - AUTO_CONTINUE_PROBE_RETRY_BACKOFF,
                    attempts: AUTO_CONTINUE_PROBE_MAX_ATTEMPTS,
                },
            );
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
            assert!(
                workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "the queue reports the hand-over it decided"
            );
            assert!(
                workbench.composer_queue.is_empty(),
                "a verdict that is not coming cannot hold a settled session's message"
            );
        });
    });
}

/// A hand-over the submission path refuses is not reported as dispatched.
///
/// The local runtime is gone, which is the one case the submission path still
/// hands a message back. The queue must report that honestly: its caller drops
/// the session's re-evaluation on a `true`, and the message would then wait for
/// an event that no longer comes.
#[gpui::test]
fn a_refused_hand_over_is_not_reported_as_dispatched(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.backend = None;
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
            assert!(
                !workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "a message that stayed in the queue was not dispatched"
            );
            assert_eq!(workbench.composer_queue.len(), 1);
            assert!(
                workbench
                    .composer_queue_paused_session_ids
                    .contains(session_id.as_str()),
                "the local-runtime fallback is the pause the reader can see"
            );
        });
    });
}

/// A live view settles a revision only for the completion it can actually see.
///
/// The streamed answer arrives as deltas, so a view's tail is routinely
/// mid-turn while the session has already settled. Caching that reading as an
/// abnormal stop pins it to the settled revision — no later event can revise
/// it — and the queued auto-send behind it waits for a verdict that will never
/// change. The final answer is the one item that proves the turn ended, and
/// only that reading settles the revision here.
#[gpui::test]
fn a_live_view_settles_only_the_completion_it_can_see(cx: &mut TestAppContext) {
    fn live_event(
        session_id: &VibexSessionId,
        sequence: i64,
        payload: TimelinePayload,
    ) -> TimelineLiveEvent {
        TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence,
            item: TimelineItem {
                id: TimelineItemId::new(),
                session_id: session_id.clone(),
                sequence,
                timestamp_ms: sequence,
                source: TimelineSource::Agent,
                kind: payload.kind(),
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload,
            },
        }
    }

    let (workbench, cx, _receiver) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    let revision = session(0).updated_at_ms;
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            // The fixture keeps the selected session's view borrowed but never
            // loads it, so its timeline is bound the way an authoritative load
            // binds one: a live projection only applies to the view's own
            // session, and the verdict rule is what this test is about.
            workbench.timeline.session_id = Some(session_id.clone());
            assert!(
                workbench.borrow_session_view_unweighed(&session_id),
                "the borrowed view is bound to the session"
            );
            let applied = workbench.apply_timeline_events_to_borrowed_view(
                &session_id,
                vec![live_event(
                    &session_id,
                    1,
                    TimelinePayload::ToolCall(ToolCallPayload {
                        tool_call_id: "tool_1".into(),
                        tool_name: "execute".into(),
                        status: ToolCallStatus::Started,
                        summary: "cargo test".into(),
                        input_summary: None,
                        output_summary: None,
                        raw_extension: None,
                    }),
                )],
                cx,
            );
            workbench.release_session_view_unweighed();
            assert!(applied.0, "the mid-turn item reached the view");
            assert!(
                workbench
                    .cached_auto_continue_turn_status(&session_id, revision)
                    .is_none(),
                "a mid-turn tail cannot judge the settled revision"
            );

            assert!(workbench.borrow_session_view_unweighed(&session_id));
            let applied = workbench.apply_timeline_events_to_borrowed_view(
                &session_id,
                vec![live_event(
                    &session_id,
                    2,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "done".into(),
                        is_final: true,
                    }),
                )],
                cx,
            );
            workbench.release_session_view_unweighed();
            assert!(applied.0, "the final answer reached the view");
            assert_eq!(
                workbench
                    .cached_auto_continue_turn_status(&session_id, revision)
                    .map(|status| status.ended_normally),
                Some(Some(true)),
                "a final answer settles the revision as a normal completion"
            );
        });
    });
}

#[gpui::test]
fn team_root_reconciliation_retains_unloaded_members_and_queued_mentions(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 3);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            group(workbench, 3);
            workbench.delegated_sessions.clear();
            workbench.selected_session_id = Some(session(1).id);
            workbench.sidebar_state.row_order =
                vec![session(0).id.to_string(), session(1).id.to_string()];
            let queued = queued_worker_message();
            workbench.composer_queue.push(queued.clone());
            workbench.composer_queue_restore_pending = true;
            workbench
                .pending_agent_turn_session_ids
                .insert(session(1).id.to_string());
            workbench.reconcile_sidebar_state();
            workbench.adopt_restored_composer_queue_if_ready(window, cx);
            assert_eq!(
                workbench
                    .ui_state
                    .sidebar
                    .organization
                    .group("team")
                    .unwrap()
                    .member_session_ids
                    .len(),
                3
            );
            assert_eq!(workbench.composer_queue, [queued]);
            assert_eq!(workbench.selected_session_id, Some(session(1).id));
            assert_eq!(
                workbench.sidebar_state.row_order,
                [session(0).id.to_string()]
            );
            assert!(
                workbench
                    .pending_agent_turn_session_ids
                    .contains(session(1).id.as_str())
            );
            assert!(
                !workbench
                    .ui_state
                    .sidebar
                    .organization
                    .placements
                    .iter()
                    .any(|placement| {
                        placement.item
                            == SidebarOrganizationItem::Session(session(1).id.to_string())
                    })
            );
            workbench.optimistically_remove_sessions(
                &BTreeSet::from([session(1).id.to_string()]),
                SidebarSessionRemoval::Delete,
            );
            assert!(workbench.composer_queue.is_empty());
            assert_eq!(
                workbench
                    .ui_state
                    .sidebar
                    .organization
                    .group("team")
                    .unwrap()
                    .member_session_ids
                    .len(),
                2
            );
        })
    });
}

#[gpui::test]
fn sidebar_authority_round_trip_preserves_order_and_folders_before_overview_loads(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 2);
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            let project_a = workbench.workspaces[0].0.id.to_string();
            let project_b = ProjectId::parse("project_local_b").unwrap();
            let workspace_b = WorkspaceId::parse("workspace_local_b").unwrap();
            workbench.workspaces.push((
                ProjectRecord {
                    id: project_b.clone(),
                    name: "Local B".to_string(),
                    root_path: "/tmp/local-b".to_string(),
                    created_at_ms: 2,
                    updated_at_ms: 2,
                },
                WorkspaceRecord {
                    id: workspace_b,
                    project_id: project_b.clone(),
                    root_path: "/tmp/local-b".to_string(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 2,
                    updated_at_ms: 2,
                },
            ));
            workbench.sessions_loaded = true;

            // Arrange local sidebar with custom project order, a root folder,
            // and a project-scoped folder holding a session.
            workbench.ui_state.sidebar.project_order =
                vec![project_b.to_string(), project_a.clone()];
            assert!(workbench.ui_state.sidebar.organization.create_folder(
                "folder_root",
                "Work",
                None,
                None,
            ));
            assert!(workbench.ui_state.sidebar.organization.create_folder(
                "folder_project_a",
                "Sprint",
                Some(project_a.clone()),
                None,
            ));
            let session_projects = workbench.sidebar_session_projects();
            assert!(workbench.ui_state.sidebar.organization.place_into_folder(
                &SidebarOrganizationItem::Project(project_b.to_string()),
                "folder_root",
                &session_projects,
            ));
            assert!(workbench.ui_state.sidebar.organization.place_into_folder(
                &SidebarOrganizationItem::Session(session(0).id.to_string()),
                "folder_project_a",
                &session_projects,
            ));
            workbench.reconcile_sidebar_state();

            let expected_project_order = workbench.ui_state.sidebar.project_order.clone();
            let expected_folders = workbench.ui_state.sidebar.organization.folders.clone();
            let expected_placements = workbench.ui_state.sidebar.organization.placements.clone();

            // Switch to a remote authority and verify generations advance.
            let overview_gen_before = workbench.agent_overview_generation;
            let workspace_ctx_gen_before = workbench.workspace_context_generation;
            workbench.reset_authority_state(cx);
            assert_ne!(workbench.agent_overview_generation, overview_gen_before);
            assert_ne!(
                workbench.workspace_context_generation,
                workspace_ctx_gen_before
            );
            assert!(!workbench.sessions_loaded);
            assert!(workbench.workspaces.is_empty());

            workbench.activate_sidebar_authority("server:remote-1", cx);
            let remote_project = ProjectId::parse("project_remote_1").unwrap();
            let remote_workspace = WorkspaceId::parse("workspace_remote_1").unwrap();
            workbench.workspaces = vec![(
                ProjectRecord {
                    id: remote_project.clone(),
                    name: "Remote".to_string(),
                    root_path: "/remote/repo".to_string(),
                    created_at_ms: 10,
                    updated_at_ms: 10,
                },
                WorkspaceRecord {
                    id: remote_workspace,
                    project_id: remote_project,
                    root_path: "/remote/repo".to_string(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                },
            )];
            workbench.sessions_loaded = true;
            workbench.reconcile_sidebar_state();

            // Switch back to local authority: `reset_authority_state` clears
            // `workspaces` and sets `sessions_loaded = false`.
            let remote_overview_gen = workbench.agent_overview_generation;
            let remote_ctx_gen = workbench.workspace_context_generation;
            workbench.reset_authority_state(cx);
            assert_ne!(workbench.agent_overview_generation, remote_overview_gen);
            assert_ne!(workbench.workspace_context_generation, remote_ctx_gen);
            workbench.activate_sidebar_authority(SidebarUiState::LOCAL_AUTHORITY, cx);

            // Simulate a live local session event arriving BEFORE local
            // `load_agent_overview` finishes (`workspaces` is still empty).
            let mut active = session(0);
            active.updated_at_ms = 999;
            active.state = AgentSessionState::Running;
            let _ = workbench.apply_desktop_event(DesktopEvent::SessionUpdated(active), cx);
            workbench.reconcile_sidebar_state();

            assert_eq!(
                workbench.ui_state.sidebar.project_order, expected_project_order,
                "local project order must survive an authority switch before overview loads"
            );
            assert_eq!(
                workbench.ui_state.sidebar.organization.folders, expected_folders,
                "local root and project-scoped folders must survive an authority switch"
            );
            assert_eq!(
                workbench.ui_state.sidebar.organization.placements, expected_placements,
                "local sidebar placements must survive early events before overview loads"
            );
        })
    });
}

#[gpui::test]
fn team_worker_revision_rearms_its_queue_and_keeps_its_lifecycle_state(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        workbench.composer_queue.push(queued_worker_message());
        workbench.auto_continue_turn_statuses.insert(
            session(1).id.to_string(),
            AutoContinueTurnStatus {
                session_updated_at_ms: 1,
                ended_normally: Some(true),
                confirmed_no_turn: false,
                explicitly_cancelled: false,
                blocked_by_terminal_error: false,
            },
        );
        let mut worker = session(1);
        worker.updated_at_ms = 10;
        worker.state = AgentSessionState::Running;
        workbench.upsert_session_snapshot(worker.clone());
        assert!(workbench.agent_session_is_active(&worker.id));
        assert!(
            workbench
                .composer_queue_ready_after_continuation_session_ids
                .contains(worker.id.as_str())
        );
        assert!(
            !workbench
                .auto_continue_turn_statuses
                .contains_key(worker.id.as_str())
        );
        assert!(!workbench.sessions.iter().any(|root| root.id == worker.id));
        worker.state = AgentSessionState::Idle;
        worker.updated_at_ms = 11;
        workbench.upsert_session_snapshot(worker.clone());
        assert!(workbench.cache_auto_continue_turn_status(&worker.id, 11, Some(true), cx));
        assert_eq!(
            workbench
                .cached_auto_continue_turn_status(&worker.id, 11)
                .unwrap()
                .ended_normally,
            Some(true)
        );
        assert!(!workbench.agent_session_is_active(&worker.id));
    });
}

/// Counts the timeline probes one session was asked for, draining the fixture's
/// observations so a test can watch them accumulate.
fn observed_timeline_probes(
    receiver: &sync_mpsc::Receiver<Observed>,
    session_id: &VibexSessionId,
) -> usize {
    let mut probes = 0;
    while let Ok(observed) = receiver.try_recv() {
        if matches!(&observed, Observed::Timeline(probed) if probed == session_id) {
            probes += 1;
        }
    }
    probes
}

/// The completion-probe attempts one session has spent on its revision.
fn probe_attempts(
    workbench: &Entity<VibexWorkbench>,
    cx: &mut VisualTestContext,
    session_id: &VibexSessionId,
) -> u8 {
    workbench.read_with(cx, |workbench, _| {
        workbench
            .auto_continue_probe_attempts
            .get(session_id.as_str())
            .map_or(0, |attempt| attempt.attempts)
    })
}

/// Whether the completion probe for one session is still in flight.
fn probe_in_flight(
    workbench: &Entity<VibexWorkbench>,
    cx: &mut VisualTestContext,
    session_id: &VibexSessionId,
) -> bool {
    workbench.read_with(cx, |workbench, _| {
        workbench
            .auto_continue_probe_tasks
            .contains_key(session_id.as_str())
    })
}

/// Drives the workbench's tasks until `ready` holds, the way
/// `TestAppContext::condition` does: a probe is a backend round trip, so its
/// completion lands after the spawn that made it.
fn pump_until(
    cx: &mut VisualTestContext,
    mut ready: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    for _ in 0..400 {
        cx.run_until_parked();
        if ready(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// An enabled session whose completion probe cannot judge its revision asks
/// again, on a bounded budget.
///
/// A background session has no other reader: its live events are dropped when
/// no view shows it, so without the retry a failed turn stayed unjudged — and
/// the countdown only appeared once the reader selected the session and its
/// load reconciled the status.
#[gpui::test]
async fn auto_continue_probe_retries_an_unjudged_revision_up_to_its_budget(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 2);
    let unfinished = session(1);
    workbench.update(cx, |workbench, cx| {
        workbench
            .auto_continue_session_ids
            .insert(unfinished.id.as_str().to_string());
        workbench.sync_auto_continue_for_session(&unfinished.id, cx);
    });
    assert!(
        probe_in_flight(&workbench, cx, &unfinished.id),
        "the sync asks the authority for an unjudged revision"
    );
    assert_eq!(
        probe_attempts(&workbench, cx, &unfinished.id),
        1,
        "the sync asks the authority once"
    );

    for attempt in 2..=AUTO_CONTINUE_PROBE_MAX_ATTEMPTS {
        // The attempt's answer is settled (and its retry armed) before the
        // backoff the retry waits on can be spent.
        assert!(
            pump_until(cx, |cx| !probe_in_flight(&workbench, cx, &unfinished.id)),
            "the attempt answers before its retry"
        );
        cx.executor()
            .advance_clock(AUTO_CONTINUE_PROBE_RETRY_BACKOFF);
        assert!(
            pump_until(cx, |cx| {
                probe_attempts(&workbench, cx, &unfinished.id) == attempt
            }),
            "an answer that cannot judge the revision is asked again"
        );
    }

    assert!(
        pump_until(cx, |cx| !probe_in_flight(&workbench, cx, &unfinished.id)),
        "the last attempt answers"
    );
    cx.executor()
        .advance_clock(AUTO_CONTINUE_PROBE_RETRY_BACKOFF * 4);
    std::thread::sleep(Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(
        probe_attempts(&workbench, cx, &unfinished.id),
        AUTO_CONTINUE_PROBE_MAX_ATTEMPTS,
        "the attempt budget bounds the retry"
    );
    assert_eq!(
        observed_timeline_probes(&receiver, &unfinished.id),
        usize::from(AUTO_CONTINUE_PROBE_MAX_ATTEMPTS),
        "every attempt reads the authority's timeline"
    );
}

/// A verdict settles its revision; an unjudged one is probed rather than
/// latched, so the next event (or the probe's own retry) can still decide.
#[gpui::test]
async fn auto_continue_does_not_settle_a_revision_without_a_verdict(cx: &mut TestAppContext) {
    let (workbench, cx, receiver) = fixture(cx, 2);
    let unfinished = session(1);
    workbench.update(cx, |workbench, cx| {
        workbench
            .auto_continue_session_ids
            .insert(unfinished.id.as_str().to_string());
        workbench.auto_continue_turn_statuses.insert(
            unfinished.id.to_string(),
            AutoContinueTurnStatus {
                session_updated_at_ms: unfinished.updated_at_ms,
                ended_normally: None,
                confirmed_no_turn: false,
                explicitly_cancelled: false,
                blocked_by_terminal_error: false,
            },
        );
        workbench.sync_auto_continue_for_session(&unfinished.id, cx);
    });
    assert!(
        pump_until(cx, |_cx| {
            observed_timeline_probes(&receiver, &unfinished.id) >= 1
        }),
        "a cached answer with no verdict does not settle the revision"
    );
    assert!(
        workbench.read_with(cx, |workbench, _| {
            !workbench
                .auto_continue_countdowns
                .contains_key(unfinished.id.as_str())
        }),
        "an idle session with no verdict does not start a countdown"
    );
}

/// A session no view shows reconciles its turn boundary from the live batch
/// that carries it, because the authority need not publish a new session
/// revision for that boundary at all.
#[gpui::test]
async fn auto_continue_asks_about_a_background_turn_boundary_without_a_view(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 2);
    let unfinished = session(1);
    workbench.update(cx, |workbench, cx| {
        workbench
            .auto_continue_session_ids
            .insert(unfinished.id.as_str().to_string());
        let payload = TimelinePayload::SystemNotice(SystemNoticePayload {
            level: SystemNoticeLevel::Info,
            message: "the turn stopped without an answer".into(),
        });
        workbench.apply_live_timeline_batch(
            vec![TimelineLiveEvent {
                session_id: unfinished.id.clone(),
                sequence: 1,
                item: TimelineItem {
                    id: TimelineItemId::parse("timeline_background_boundary").unwrap(),
                    session_id: unfinished.id.clone(),
                    sequence: 1,
                    timestamp_ms: 1,
                    source: TimelineSource::Provider,
                    kind: payload.kind(),
                    correlation_id: None,
                    provider_correlation_id: None,
                    redaction_state: TimelineRedactionState::None,
                    execution_attribution: None,
                    payload_depth: vibex_core::TimelinePayloadDepth::Summary,
                    payload,
                },
            }],
            cx,
        );
    });
    assert!(
        pump_until(cx, |_cx| {
            observed_timeline_probes(&receiver, &unfinished.id) >= 1
        }),
        "an unseen session's boundary asks the authority for its outcome"
    );
}

#[gpui::test]
async fn team_queued_session_recovery_uses_metadata_and_drops_only_confirmed_deletions(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 2);
    // One message, kept so the assertion compares against the entry the
    // recovery actually restored — including the key it submits with.
    let surviving = queued_worker_message();
    let surviving_for_queue = surviving.clone();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.delegated_sessions.clear();
            workbench.composer_queue.push(surviving_for_queue.clone());
            let mut deleted = queued_worker_message();
            deleted.id = 2;
            deleted.session_id = session(2).id;
            workbench.composer_queue.push(deleted);
            for id in [1, 2] {
                workbench.load_queued_session(
                    session(id).id,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                );
            }
        })
    });
    cx.condition(&workbench, |workbench, _| {
        workbench.composer_queue_session_loads.is_empty()
    })
    .await;
    workbench.read_with(cx, |workbench, _| {
        assert!(
            workbench
                .registered_session(session(1).id.as_str())
                .is_some()
        );
        assert_eq!(workbench.composer_queue, std::slice::from_ref(&surviving));
        assert_eq!(workbench.sessions.len(), 1);
    });
    assert!(
        receiver.try_recv().is_err(),
        "recovering queued session identities does not open their timelines"
    );
}

#[gpui::test]
fn team_page_refresh_evicts_removed_descendant_branches(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 4);
    workbench.update(cx, |workbench, cx| {
        for node in [
            node(0, None, 2),
            node(1, Some(0), 1),
            node(2, Some(0), 0),
            node(3, Some(1), 0),
        ] {
            workbench
                .delegated_tree
                .insert(node.session_ref.id.clone(), node);
        }
        for (parent, children) in [(0, vec![1, 2]), (1, vec![3]), (3, Vec::new())] {
            workbench.delegated_pages.insert(
                Some(session(parent).id.to_string()),
                DelegatedBranchPage {
                    session_ids: children
                        .into_iter()
                        .map(|id| session(id).id.to_string())
                        .collect(),
                    ..Default::default()
                },
            );
        }
        workbench.apply_delegated_page(
            Some(session(0).id.to_string()),
            false,
            SessionTreePage {
                nodes: vec![node(2, Some(0), 0)],
                ancestors: vec![node(0, None, 1)],
                registry: vec![session(0), session(2)],
                ..Default::default()
            },
            cx,
        );
        for id in [1, 3] {
            assert!(
                !workbench
                    .delegated_tree
                    .contains_key(session(id).id.as_str())
            );
            assert!(
                !workbench
                    .delegated_sessions
                    .contains_key(session(id).id.as_str())
            );
            assert!(
                !workbench
                    .delegated_pages
                    .contains_key(&Some(session(id).id.to_string()))
            );
        }
        assert_eq!(
            workbench.delegated_children(session(0).id.as_str()).len(),
            1
        );
    });
}

#[gpui::test]
fn team_tree_collapse_and_keyboard_order_follow_grouped_and_compact_rows(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 4);
    workbench.update(cx, |workbench, _| {
        for node in [
            node(0, None, 2),
            node(1, Some(0), 1),
            node(2, Some(0), 0),
            node(3, Some(1), 0),
        ] {
            workbench
                .delegated_tree
                .insert(node.session_ref.id.clone(), node);
        }
        for (parent, children) in [(0, vec![1, 2]), (1, vec![3])] {
            workbench.delegated_pages.insert(
                Some(session(parent).id.to_string()),
                DelegatedBranchPage {
                    session_ids: children
                        .into_iter()
                        .map(|index| session(index).id.to_string())
                        .collect(),
                    ..Default::default()
                },
            );
        }
    });
    draw(cx);
    let expected: Vec<_> = [0, 1, 3, 2]
        .into_iter()
        .map(|index| session(index).id.to_string())
        .collect();
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
        expected
    );
    // The toggle is painted only while its row is hovered, so the pointer has to
    // arrive before the button is there to click.
    let root_row = cx
        .debug_bounds("sidebar-session-row-session_team_0")
        .expect("the root session row is rendered");
    assert!(
        cx.debug_bounds("sidebar-delegated-toggle-session_team_0")
            .is_none(),
        "the branch toggle stays out of the row until the pointer arrives"
    );
    reveal_branch_toggle(cx, root_row.center());
    let disclosure = cx
        .debug_bounds("sidebar-delegated-toggle-session_team_0")
        .expect("hovering the row reveals its branch toggle");
    cx.simulate_click(disclosure.center(), Modifiers::none());
    draw(cx);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
        [session(0).id.to_string()]
    );
    cx.simulate_click(disclosure.center(), Modifiers::none());
    draw(cx);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let focus = workbench.delegated_row_focus.borrow()[session(0).id.as_str()].clone();
            window.focus(&focus, cx);
        });
    });
    cx.simulate_keystrokes("down");
    cx.update(|window, cx| {
        assert!(
            workbench.read(cx).delegated_row_focus.borrow()[session(1).id.as_str()]
                .is_focused(window)
        )
    });
    for hierarchy in [
        SidebarHierarchyMode::Compact,
        SidebarHierarchyMode::Detailed,
    ] {
        workbench.update(cx, |workbench, cx| {
            if workbench
                .ui_state
                .sidebar
                .organization
                .group("team")
                .is_none()
            {
                group(workbench, 4);
            }
            workbench.ui_state.sidebar.hierarchy_mode = hierarchy;
            workbench.invalidate_sidebar_projection_cache();
            cx.notify();
        });
        draw(cx);
        assert_eq!(
            workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
            expected
        );
    }
}

/// Double-clicking a root session row opens inline rename without folding its
/// branch, while double-clicking a delegated child row toggles its own branch
/// closed and open again.
#[gpui::test]
fn double_clicking_a_session_row_toggles_its_branch(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 4);
    workbench.update(cx, |workbench, _| {
        for node in [
            node(0, None, 2),
            node(1, Some(0), 1),
            node(2, Some(0), 0),
            node(3, Some(1), 0),
        ] {
            workbench
                .delegated_tree
                .insert(node.session_ref.id.clone(), node);
        }
        for (parent, children) in [(0, vec![1, 2]), (1, vec![3])] {
            workbench.delegated_pages.insert(
                Some(session(parent).id.to_string()),
                DelegatedBranchPage {
                    session_ids: children
                        .into_iter()
                        .map(|index| session(index).id.to_string())
                        .collect(),
                    ..Default::default()
                },
            );
        }
    });
    draw(cx);
    let expected: Vec<_> = [0, 1, 3, 2]
        .into_iter()
        .map(|index| session(index).id.to_string())
        .collect();
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
        expected
    );
    let root_row = cx
        .debug_bounds("sidebar-session-row-session_team_0")
        .expect("the root session row is rendered");
    double_click(cx, root_row.center());
    draw(cx);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.sidebar_rename_target.clone()),
        Some(SidebarRenameTarget::Session(session(0).id)),
        "double-clicking a root session row enters inline rename"
    );
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
        expected,
        "entering inline rename on a root session row leaves its branch expanded"
    );
    workbench.update(cx, |workbench, cx| workbench.cancel_sidebar_rename(cx));
    draw(cx);
    // A delegated child row owns a branch of its own and toggles it on double click.
    let child_row = cx
        .debug_bounds("sidebar-delegated-row-session_team_1")
        .expect("the delegated row is rendered");
    double_click(cx, child_row.center());
    draw(cx);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
        [0, 1, 2].map(|index| session(index).id.to_string()),
        "a double click on a child row folds its own children"
    );
    double_click(cx, child_row.center());
    draw(cx);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_visible_order()),
        expected,
        "the same gesture opens the child branch again"
    );
}

/// A delegated row is the session row's own shape one level down.
///
/// The branch's trunk leaves the parent row's Agent logo, its elbow lands on the
/// child's logo, and the child's status column ends on the parent's right edge —
/// the three things that make a delegated session read as a session parked under
/// its parent instead of a different kind of row.
#[gpui::test]
fn delegated_rows_branch_from_the_parent_logo_and_share_its_columns(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 3);
    workbench.update(cx, |workbench, _| {
        for node in [node(0, None, 2), node(1, Some(0), 0), node(2, Some(0), 0)] {
            workbench
                .delegated_tree
                .insert(node.session_ref.id.clone(), node);
        }
        workbench.delegated_pages.insert(
            Some(session(0).id.to_string()),
            DelegatedBranchPage {
                session_ids: vec![session(1).id.to_string(), session(2).id.to_string()],
                ..Default::default()
            },
        );
    });
    draw(cx);
    let parent_logo = cx
        .debug_bounds("sidebar-session-logo-session_team_0")
        .expect("the root row draws its Agent logo");
    let parent_status = cx
        .debug_bounds("sidebar-session-status-session_team_0")
        .expect("the root row keeps its status column");
    let child_logo = cx
        .debug_bounds("delegated-logo-session_team_1")
        .expect("the delegated row draws its Agent logo");
    let child_status = cx
        .debug_bounds("sidebar-delegated-status-session_team_1")
        .expect("the delegated row paints the session status column every row paints");
    let trunk = cx
        .debug_bounds("delegated-trunk-session_team_1-0")
        .expect("a child row draws the trunk of its own level");
    let elbow = cx
        .debug_bounds("delegated-elbow-session_team_1-0")
        .expect("a child row draws the elbow into its logo");

    assert!(
        (trunk.left() - parent_logo.center().x).abs() <= px(0.5),
        "the trunk leaves the center of the parent row's Agent logo: {trunk:?} vs {parent_logo:?}"
    );
    assert!(
        (elbow.right() - child_logo.left()).abs() <= px(0.5),
        "the elbow stops where the child's Agent logo begins: {elbow:?} vs {child_logo:?}"
    );
    assert!(
        (elbow.center().y - child_logo.center().y).abs() <= px(1.0),
        "the elbow meets the child's logo on its own line"
    );
    assert!(
        (child_status.right() - parent_status.right()).abs() <= px(0.5),
        "both rows end their status on one vertical line: {child_status:?} vs {parent_status:?}"
    );
    assert_eq!(
        child_status.size.width, parent_status.size.width,
        "a delegated row reserves the session row's status column"
    );

    // A branch's trunk carries on to the next sibling; the last child's stops at
    // its own elbow instead of running past the branch.
    let next_trunk = cx
        .debug_bounds("delegated-trunk-session_team_2-0")
        .expect("the last child still draws its elbow's trunk");
    let next_elbow = cx
        .debug_bounds("delegated-elbow-session_team_2-0")
        .expect("the last child draws its elbow");
    assert!(
        trunk.size.height > next_trunk.size.height,
        "the last child stops its trunk at the elbow"
    );
    assert!(
        next_trunk.bottom() <= next_elbow.center().y + px(1.0),
        "the last trunk never runs past the branch it closes"
    );
}

/// A row reports the session it stands for, whatever list draws it.
///
/// The delegated child rows resolve their state through the same projection the
/// navigation rows use, from the child's own live snapshot — never from the
/// ownership node, whose task phase moves when the delegation record does and
/// not when the session does. A task that failed and was then continued keeps
/// `Failed` while its session works again, and the row above and the row below
/// would otherwise describe one session two ways.
#[gpui::test]
fn a_row_reports_the_state_its_session_projection_resolves(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 3);
    let child = session(1).id.as_str().to_string();
    let mut working = session(1);
    working.state = AgentSessionState::Running;
    workbench.update(cx, |workbench, _| {
        let mut failed = node(1, Some(0), 0);
        failed.task_phase = Some(DelegationTaskPhase::Failed);
        workbench.delegated_tree.insert(child.clone(), failed);
        workbench
            .delegated_sessions
            .insert(child.clone(), working.clone());
    });
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .sidebar_session_row_state(&working)),
        AgentSessionState::Running,
        "the row reads the session's own snapshot, not the task phase"
    );

    // The projections a session row folds in hold for every row: a local
    // dispatch is optimistic, and a request parked on the user outranks both it
    // and the still-open provider turn.
    let mut stopped = working.clone();
    stopped.state = AgentSessionState::Idle;
    workbench.update(cx, |workbench, _| {
        workbench
            .pending_agent_turn_session_ids
            .insert(child.clone());
    });
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .sidebar_session_row_state(&stopped)),
        AgentSessionState::Running,
        "a dispatched turn shows progress before the authority admits it"
    );
    workbench.update(cx, |workbench, _| {
        workbench
            .pending_user_request_ids
            .insert(child.clone(), BTreeSet::new());
    });
    // A card that arrives mid-turn is the one case the live index must decide:
    // the turn keeps streaming, so the persisted state is still `Running`, and
    // the row has to ask for the answer rather than spin.
    let mut parked_on_card = stopped.clone();
    parked_on_card.state = AgentSessionState::Running;
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .sidebar_session_row_state(&parked_on_card)),
        AgentSessionState::NeedsInput,
        "a request parked on the user is not progress"
    );
    // Once the session settles, the index entry is stale by definition — an
    // interrupted card is cancelled without a resolution item — so the row
    // reports the persisted state instead of asking about a card that is gone.
    workbench.update(cx, |workbench, _| {
        workbench.pending_agent_turn_session_ids.remove(&child);
    });
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .sidebar_session_row_state(&stopped)),
        AgentSessionState::Idle,
        "a settled session cannot still be parked on an abandoned card"
    );
}

/// The authority's own settle ends a locally dispatched turn's optimism.
///
/// The optimistic flag covers the stretch between a local dispatch and the
/// authority admitting the turn, and it must not outlive the turn it speaks
/// for. It used to be cleared only when the submission's future returned, which
/// can trail the settle by the submission's own post-turn work — collapsing a
/// long turn's streamed rows is unbounded — so the sidebar kept painting a
/// finished turn as running while the row's persisted state already read idle.
#[gpui::test]
fn an_authoritative_settle_answers_the_dispatch_it_belongs_to(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    let mut idle = session(0);
    idle.state = AgentSessionState::Idle;
    idle.updated_at_ms = 50;
    let mut running = idle.clone();
    running.state = AgentSessionState::Running;
    running.updated_at_ms = 60;
    let mut settled = idle.clone();
    settled.updated_at_ms = 70;

    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(idle.clone());
        workbench.set_session_turn_pending(&session_id, true);
    });
    assert!(
        workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "a local dispatch shows progress before the authority admits it"
    );

    // A snapshot read before the dispatch still describes the revision the
    // dispatch started from, so it cannot be mistaken for the turn's settle.
    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(idle.clone());
    });
    assert!(
        workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "a snapshot from before the dispatch is not an answer to it"
    );

    // The authority admits the turn; the flag stays for as long as it runs.
    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(running.clone());
    });
    assert!(
        workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "an admitted turn keeps the flag while it runs"
    );

    // The turn settles while the submission that armed the flag is still busy,
    // and the row follows the authority instead of the submission.
    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(settled.clone());
    });
    assert!(
        !workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "the settle answers the dispatch, whatever its submission is still doing"
    );
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .sidebar_session_row_state(&settled)),
        AgentSessionState::Idle,
        "the row reports the state the authority settled on"
    );
}

/// A dispatch armed from a turn that is already running is admitted at once.
///
/// A native steer joins a turn no local submission owns, so no submission
/// future would ever clear its flag: the turn's own settle is the only answer
/// it can get.
#[gpui::test]
fn a_dispatch_that_joins_a_running_turn_is_answered_by_that_turn(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    let mut running = session(0);
    running.state = AgentSessionState::Running;
    running.updated_at_ms = 30;
    let mut settled = running.clone();
    settled.state = AgentSessionState::Idle;
    settled.updated_at_ms = 40;

    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(running.clone());
        workbench.set_session_turn_pending(&session_id, true);
    });
    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(settled.clone());
    });
    assert!(
        !workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "the steered turn's settle is the answer the injection can get"
    );
}

/// A row the workbench never saw settle still reports the dispatch.
///
/// `Initializing` is the runtime being prepared, not a turn the authority
/// admitted, so the optimism the dispatch armed has not been answered yet.
#[gpui::test]
fn a_preparing_runtime_keeps_the_dispatch_optimism(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    let mut preparing = session(0);
    preparing.state = AgentSessionState::Initializing;
    preparing.updated_at_ms = 10;

    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(preparing.clone());
        workbench.set_session_turn_pending(&session_id, true);
        workbench.upsert_session_snapshot(preparing.clone());
    });
    assert!(
        workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "a runtime still being prepared has not answered the dispatch"
    );
}

/// A settle the workbench never saw admitted still answers the dispatch.
///
/// The turn can run and finish between two snapshots this client sees — a fast
/// turn, or a reader whose only session news is the authoritative list. The
/// settled snapshot the authority wrote after the dispatch is the turn's
/// boundary either way. Requiring an observed `Running` in between pinned the
/// flag forever, and because the flag holds the one global pre-send queue
/// fence, one such session froze every queued auto-send behind it.
#[gpui::test]
fn a_settle_without_an_observed_admission_answers_the_dispatch(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    let mut idle = session(0);
    idle.state = AgentSessionState::Idle;
    idle.updated_at_ms = 10;
    let mut settled = idle.clone();
    settled.updated_at_ms = 40;

    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(idle.clone());
        workbench.set_session_turn_pending(&session_id, true);
    });
    assert!(
        workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "the dispatch has not been answered by a snapshot from before it"
    );
    workbench.update(cx, |workbench, _| {
        workbench.upsert_session_snapshot(settled.clone());
    });
    assert!(
        !workbench.read_with(cx, |workbench, _| workbench
            .session_turn_pending(&session_id)),
        "the settle the authority wrote after the dispatch ends the optimism"
    );
}

#[gpui::test]
fn team_presentation_recovers_missing_groups_preserves_manual_layout_and_respects_authority(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let mut command = GroupPresentationCommand {
            group_id: SessionGroupId::parse("group_team").unwrap(),
            operation_id: None,
            name: "Team".into(),
            workspace_ref: VibexUseRef::new(VibexUseResourceKind::Workspace, "workspace_team"),
            member_session_refs: vec![
                VibexUseRef::session(&session(0).id),
                VibexUseRef::session(&session(1).id),
            ],
            layout: SessionGroupLayoutIntent::default(),
            expected_revision: None,
            activation_policy: PresentationActivationPolicy::IfCurrentTeam,
            focus_session_ref: Some(VibexUseRef::session(&session(1).id)),
            present: true,
            presentation_only: true,
        };
        workbench.selected_session_id = Some(session(2).id);
        let result = workbench.apply_group_presentation(&command, cx).unwrap();
        assert_eq!(result.state, PresentationState::Deferred);
        assert!(
            workbench
                .ui_state
                .sidebar
                .organization
                .group("group_team")
                .is_some()
        );
        assert_eq!(workbench.selected_session_id, Some(session(2).id));
        workbench.selected_session_id = Some(session(0).id);
        workbench.apply_group_presentation(&command, cx).unwrap();
        assert_eq!(workbench.selected_session_id, Some(session(1).id));
        workbench
            .ui_state
            .sidebar
            .organization
            .group_mut("group_team")
            .unwrap()
            .merge_panes();
        workbench.sync_user_session_group("group_team");
        let layout = workbench
            .ui_state
            .sidebar
            .organization
            .group("group_team")
            .unwrap()
            .pane_layout
            .tree
            .clone();
        command.layout.preset = SessionGroupLayoutPreset::Grid;
        command.focus_session_ref = None;
        workbench.apply_group_presentation(&command, cx).unwrap();
        assert_eq!(
            workbench
                .ui_state
                .sidebar
                .organization
                .group("group_team")
                .unwrap()
                .pane_layout
                .tree,
            layout
        );
        workbench.ui_state.sidebar.switch_authority("server:other");
        assert_eq!(
            workbench
                .apply_group_presentation(&command, cx)
                .unwrap()
                .reason,
            Some(VibexUseUnavailableReason::ForeignAuthority)
        );
        assert!(workbench.ui_state.sidebar.organization.groups.is_empty());
    });
}

/// A restored entry whose submission already reached the provider is dropped.
///
/// The queue's removal is persisted through a throttled write, so an entry can
/// outlive its own send. Replaying it would either send the message twice or —
/// now that the entry carries its key — be refused as a payload conflict. The
/// adoption pass asks the authority instead, and only a record that may have
/// reached a provider is dropped; a failed or pending submission stays queued
/// so its own worker can finish it.
#[gpui::test]
async fn a_restored_entry_the_authority_already_accepted_is_not_replayed(cx: &mut TestAppContext) {
    use vibex_core::{MessageSubmissionStatus, SendAgentMessageRequest};

    let (workbench, cx, _) = fixture(cx, 1);
    let (runtime, _home) = attach_team_runtime(&workbench, cx).await;
    let coordinator = runtime
        .agent()
        .manager()
        .message_submission_coordinator()
        .expect("the isolated runtime installs a coordinator");
    let session_id = session(0).id.clone();

    // One message that really was sent, and one whose send never landed.
    let delivered = head_queue_message(1, &session_id, None);
    let pending = head_queue_message(2, &session_id, None);
    {
        let mut conn = open_database(&runtime.config().database_path).unwrap();
        for message in [&delivered, &pending] {
            vibex_db::MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &SendAgentMessageRequest {
                    session_id: session_id.clone(),
                    message_idempotency_key: message.dispatch_key.clone(),
                    desired_runtime: message.desired_runtime.clone(),
                    text: message.text.clone(),
                    attachments: Vec::new(),
                    reasoning_effort: message.desired_runtime.reasoning_effort.clone(),
                    correlation_id: None,
                    delivery: vibex_core::UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: vibex_core::MessageProvenance::HumanInput,
                    mentions: Vec::new(),
                },
            )
            .unwrap();
        }
        let record = vibex_db::MessageSubmissionRepository::get_by_key(
            &conn,
            &session_id,
            &delivered.dispatch_key,
        )
        .unwrap()
        .unwrap();
        // Walk the submission to the one state that means "the provider may
        // already have this": a replay of it would be a second turn.
        for (from, to) in [
            (
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            ),
            (
                MessageSubmissionStatus::ReadyToDispatch,
                MessageSubmissionStatus::AboutToPrompt,
            ),
            (
                MessageSubmissionStatus::AboutToPrompt,
                MessageSubmissionStatus::AmbiguousPromptDispatch,
            ),
        ] {
            vibex_db::MessageSubmissionRepository::advance_status(
                &conn,
                &record.submission_id,
                from,
                to,
            )
            .unwrap();
        }
    }
    assert!(
        coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id: session_id.clone(),
                message_idempotency_key: delivered.dispatch_key.clone(),
            })
            .is_ok()
    );

    cx.update(|_window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.composer_queue = vec![delivered.clone(), pending.clone()];
            workbench.prune_composer_queue_against_submissions(cx);
            assert_eq!(
                workbench.composer_queue,
                vec![pending],
                "only the entry whose send reached the provider is dropped"
            );
        });
    });
}

#[gpui::test]
async fn team_batch_group_moves_and_removals_update_every_durable_definition(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 6);
    let (runtime, _home) = attach_team_runtime(&workbench, cx).await;
    let conn = open_database(&runtime.config().database_path).unwrap();
    let members = |indexes: &[usize]| {
        indexes
            .iter()
            .map(|index| session(*index).id)
            .collect::<Vec<_>>()
    };
    let session_ids = |indexes: &[usize]| {
        members(indexes)
            .into_iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
    };
    workbench.update(cx, |workbench, _| {
        let (project, workspace) = &workbench.workspaces[0];
        let session_workspaces = workbench.sidebar_session_workspaces();
        for (group_id, indexes) in [
            ("group_destination", vec![0]),
            ("group_source", vec![1, 2]),
            ("group_emptied", vec![3]),
            ("group_untouched", vec![4, 5]),
        ] {
            GroupPresentationRepository::reserve_or_get(
                &conn,
                None,
                "session:team",
                group_id,
                &SessionGroupScope::Workspace {
                    workspace_ref: VibexUseRef::new(
                        VibexUseResourceKind::Workspace,
                        workspace.id.as_str(),
                    ),
                },
                group_id,
                &members(&indexes),
                &SessionGroupLayoutIntent::default(),
                group_id,
            )
            .unwrap();
            assert!(workbench.ui_state.sidebar.organization.create_group(
                group_id,
                group_id,
                project.id.as_str(),
                workspace.id.as_str(),
                &session_ids(&indexes),
                &session_workspaces,
                None,
            ));
            workbench
                .ui_state
                .sidebar
                .organization
                .group_mut(group_id)
                .unwrap()
                .set_automatic_layout(SessionGroupLayoutIntent::default(), 80.0);
        }
    });
    let revision = workbench.update(cx, |workbench, cx| {
        workbench.add_sessions_to_group_from_menu("group_destination", &session_ids(&[1, 3]), cx);
        assert!(workbench.persistence_note.is_none());
        workbench.sidebar_organization_view().revision
    });
    for (group_id, expected) in [
        ("group_destination", vec![0, 1, 3]),
        ("group_source", vec![2]),
    ] {
        let saved = GroupPresentationRepository::get(&conn, group_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.member_session_ids, members(&expected));
        assert!(!saved.created_by_caller);
        assert_eq!(saved.client_revision, Some(revision));
    }
    assert!(
        GroupPresentationRepository::get(&conn, "group_emptied")
            .unwrap()
            .is_none()
    );
    let untouched = GroupPresentationRepository::get(&conn, "group_untouched")
        .unwrap()
        .unwrap();
    assert_eq!(untouched.member_session_ids, members(&[4, 5]));
    assert!(untouched.created_by_caller);
    assert_eq!(untouched.client_revision, None);

    let revision = workbench.update(cx, |workbench, cx| {
        workbench.remove_sessions_from_groups_from_menu(&session_ids(&[0, 1, 2, 4]), cx);
        assert!(workbench.persistence_note.is_none());
        workbench.sidebar_organization_view().revision
    });
    for (group_id, expected) in [("group_destination", vec![3]), ("group_untouched", vec![5])] {
        let saved = GroupPresentationRepository::get(&conn, group_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.member_session_ids, members(&expected));
        assert!(!saved.created_by_caller);
        assert_eq!(saved.client_revision, Some(revision));
    }
    assert!(
        GroupPresentationRepository::get(&conn, "group_source")
            .unwrap()
            .is_none()
    );

    // Matching ids on another authority cannot remove the local definitions.
    workbench.update(cx, |workbench, _| {
        workbench.ui_state.sidebar.switch_authority("server:other");
        workbench.sync_user_session_groups(&BTreeSet::from([
            "group_destination".to_string(),
            "group_untouched".to_string(),
        ]));
    });
    assert!(
        GroupPresentationRepository::get(&conn, "group_destination")
            .unwrap()
            .is_some()
    );
    assert!(
        GroupPresentationRepository::get(&conn, "group_untouched")
            .unwrap()
            .is_some()
    );
    cx.update(|_, cx| {
        gpui_tokio::Tokio::spawn(cx, async move { runtime.shutdown().await.unwrap() })
    })
    .await
    .unwrap();
}

#[gpui::test]
fn team_capacity_rejected_transfers_keep_source_group_ownership(cx: &mut TestAppContext) {
    let limit = vibex_desktop_model::SESSION_GROUP_MEMBER_LIMIT;
    let (workbench, cx, _) = fixture(cx, limit + 2);
    workbench.update(cx, |workbench, cx| {
        group(workbench, limit);
        let session_workspaces = workbench.sidebar_session_workspaces();
        for (group_id, index) in [("accepted", limit), ("rejected", limit + 1)] {
            assert!(workbench.ui_state.sidebar.organization.create_group(
                group_id,
                group_id,
                session(0).project_id.as_str(),
                session(0).workspace_id.as_str(),
                &[session(index).id.to_string()],
                &session_workspaces,
                None,
            ));
            workbench
                .ui_state
                .sidebar
                .organization
                .group_mut(group_id)
                .unwrap()
                .set_automatic_layout(SessionGroupLayoutIntent::default(), 80.0);
        }
        let source_groups = workbench.ui_state.sidebar.organization.clone();
        let moving = [
            session(limit).id.to_string(),
            session(limit + 1).id.to_string(),
        ];
        workbench.add_sessions_to_group_from_menu("team", &moving, cx);
        assert_eq!(workbench.ui_state.sidebar.organization, source_groups);

        assert!(
            workbench
                .ui_state
                .sidebar
                .organization
                .remove_sessions_from_group("team", &[session(limit - 1).id.to_string()])
        );
        workbench.add_sessions_to_group_from_menu("team", &moving, cx);
        assert!(
            workbench
                .ui_state
                .sidebar
                .organization
                .group("accepted")
                .is_none()
        );
        assert_eq!(
            workbench
                .ui_state
                .sidebar
                .organization
                .group_of_session(&moving[0]),
            Some("team"),
        );
        assert_eq!(
            workbench.ui_state.sidebar.organization.group("rejected"),
            source_groups.group("rejected"),
            "a capacity rejection must not transfer ownership of the source group",
        );
    });
}

/// The Archived page has to answer the question an empty list raises: is the
/// inactivity window running at all, and how far is the oldest session from
/// it? The pass is silent by design, so the page reads the window's own
/// report — including the batch a narrowed window retires in one go.
#[gpui::test]
fn auto_archive_status_explains_the_window_and_the_last_check(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let now_ms = 40 * AUTO_ARCHIVE_MILLIS_PER_DAY;
        let mut oldest = session(0);
        oldest.created_at_ms = 0;
        oldest.last_message_at_ms = 0;
        let mut recent = session(1);
        recent.created_at_ms = 38 * AUTO_ARCHIVE_MILLIS_PER_DAY;
        recent.last_message_at_ms = recent.created_at_ms;
        let mut pinned = session(2);
        pinned.last_message_at_ms = 0;
        let mut sessions = vec![oldest, recent, pinned.clone()];
        for index in 3..15 {
            let mut aged = session(index);
            aged.created_at_ms = 0;
            aged.last_message_at_ms = 0;
            sessions.push(aged);
        }
        workbench.sessions = sessions;
        workbench.sidebar_state.pinned_ids = BTreeSet::from([pinned.id.to_string()]);

        // Nothing to report while the window is off.
        assert_eq!(workbench.auto_archive_status(now_ms), None);

        // A pinned session is a deliberate keep, so it is not what the window
        // reports as waiting: the line names the oldest session the window can
        // still act on, which is what tells the reader the window has simply
        // not been reached yet.
        workbench.ui_state.session.auto_archive_after_days = Some(30);
        let status = workbench
            .auto_archive_status(now_ms)
            .expect("an on window reports");
        assert_eq!(
            status,
            AutoArchiveStatus {
                window_days: 30,
                eligible_sessions: 14,
                oldest_idle_days: Some(40),
                last_pass: None,
            }
        );
        let label = auto_archive_status_label(&status);
        assert!(label.contains("40") && label.contains("30"), "{label}");

        // Narrowing the window retires the backlog in one pass, and the page
        // names that batch instead of leaving the reader to notice the rows.
        workbench.ui_state.session.auto_archive_after_days = Some(7);
        assert!(workbench.apply_auto_archive_sessions(now_ms, cx));
        let status = workbench
            .auto_archive_status(now_ms)
            .expect("an on window reports");
        assert_eq!(
            status
                .last_pass
                .map(|pass| (pass.window_days, pass.archived)),
            Some((7, 13))
        );
        let label = auto_archive_status_label(&status);
        assert!(label.contains("13") && label.contains('7'), "{label}");

        // The batch belongs to the window that produced it: a reader who
        // widens the window again is back to "nothing archived yet" rather
        // than reading a count that no longer describes this policy.
        workbench.ui_state.session.auto_archive_after_days = Some(14);
        let status = workbench
            .auto_archive_status(now_ms)
            .expect("an on window reports");
        assert_eq!(status.last_pass, None);
    });
}

#[gpui::test]
async fn team_root_listing_and_worker_updates_keep_automatic_archive_off_unloaded_workers(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 2);
    let (runtime, _home) = attach_team_runtime(&workbench, cx).await;
    let conn = open_database(&runtime.config().database_path).unwrap();
    SessionOwnershipRepository::upsert(&conn, &session(1).id, &session(0).id, None).unwrap();
    let mut worker = SessionRepository::get(&conn, &session(1).id)
        .unwrap()
        .unwrap();
    let backend = Arc::new(NativeBackend::new(runtime.clone())).facade();
    let roots = cx
        .update(|_, cx| {
            gpui_tokio::Tokio::spawn(cx, async move {
                backend.agent().list_sessions(false).await.unwrap()
            })
        })
        .await
        .unwrap();
    assert_eq!(
        roots.iter().map(|session| &session.id).collect::<Vec<_>>(),
        [&session(0).id]
    );
    workbench.update(cx, |workbench, cx| {
        workbench.sessions = roots;
        workbench.delegated_sessions.clear();
        assert!(workbench.delegated_tree.is_empty());
        assert!(workbench.delegated_pages.is_empty());
        let now_ms = 40 * AUTO_ARCHIVE_MILLIS_PER_DAY;
        assert!(workbench.auto_archive_candidates(now_ms).is_empty());
        workbench.ui_state.session.auto_archive_after_days = Some(30);
        assert_eq!(workbench.auto_archive_candidates(now_ms), [session(0).id]);

        // The first broadcast arrives before any ownership page. Later
        // broadcasts update that registry entry without promoting it to a root.
        for revision in [2, 3] {
            worker.updated_at_ms = revision;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(worker.clone()), cx);
            assert_eq!(workbench.sessions.len(), 1);
            assert_eq!(
                workbench.registered_session(worker.id.as_str()),
                Some(&worker)
            );
            assert_eq!(workbench.auto_archive_candidates(now_ms), [session(0).id]);
            assert!(workbench.delegated_tree.is_empty());
        }
        assert!(workbench.delegated_roots_dirty);
    });
    cx.update(|_, cx| {
        gpui_tokio::Tokio::spawn(cx, async move { runtime.shutdown().await.unwrap() })
    })
    .await
    .unwrap();
}

#[gpui::test]
fn team_background_page_refresh_never_borrows_the_loading_row(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 4);
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            // Ownership pages only load on an authority that can read the tree.
            workbench
                .backend
                .as_ref()
                .expect("fixture backend")
                .replace_capabilities(BackendCapabilitySnapshot::desktop_native_v1());
            workbench.delegated_pages.insert(
                None,
                DelegatedBranchPage {
                    session_ids: vec![session(1).id.to_string()],
                    next_cursor: Some("cursor_1".into()),
                    ..Default::default()
                },
            );

            // The periodic pass fetches silently: the sidebar's "Loading
            // sessions" row belongs to a reader who asked for the page, not to
            // a poll that runs every few seconds.
            workbench.load_delegated_page(None, false, DelegatedPageLoad::Background, cx);
            let page = &workbench.delegated_pages[&None];
            assert!(!page.loading, "a background pass must not claim the row");
            assert!(page.in_flight, "the pass still dedupes against itself");

            // An explicit load keeps the row it always had.
            workbench.delegated_pages.get_mut(&None).unwrap().in_flight = false;
            workbench.load_delegated_page(None, false, DelegatedPageLoad::Interactive, cx);
            assert!(workbench.delegated_pages[&None].loading);

            // A failed background pass over rows that are already on screen
            // stays quiet: alternating retry and data every few seconds is the
            // flicker this split exists to remove. An empty page and an
            // explicit load may still claim the retry row.
            workbench.delegated_pages.get_mut(&None).unwrap().in_flight = false;
            workbench.record_delegated_page_failure(
                &None,
                DelegatedPageLoad::Background,
                "offline".into(),
            );
            assert!(workbench.delegated_pages[&None].error.is_none());
            workbench.record_delegated_page_failure(
                &None,
                DelegatedPageLoad::Interactive,
                "offline".into(),
            );
            assert_eq!(
                workbench.delegated_pages[&None].error.as_deref(),
                Some("offline")
            );
            let empty = workbench.delegated_pages.get_mut(&None).unwrap();
            empty.error = None;
            empty.session_ids.clear();
            workbench.record_delegated_page_failure(
                &None,
                DelegatedPageLoad::Background,
                "offline".into(),
            );
            assert_eq!(
                workbench.delegated_pages[&None].error.as_deref(),
                Some("offline"),
                "a branch with nothing to show still reports its failure"
            );
        });
    });
}

/// The pager is not a sidebar footer.
///
/// The root page pages ownership metadata for sessions the sidebar already
/// lists, so it draws no row of its own: a full-width "Load more sessions"
/// button under the project list read as a paged session list and did nothing
/// visible when clicked. A branch still pages under the row that owns it, and
/// a branch the branch limit refused is answered in the same place.
#[gpui::test]
fn team_delegated_pager_stays_under_its_branch(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 4);
    workbench.update(cx, |workbench, _| {
        workbench
            .delegated_tree
            .insert(session(1).id.to_string(), node(1, Some(0), 0));
        workbench.delegated_pages.insert(
            Some(session(0).id.to_string()),
            DelegatedBranchPage {
                session_ids: vec![session(1).id.to_string()],
                next_cursor: Some("cursor_branch".into()),
                ..Default::default()
            },
        );
    });
    draw(cx);
    assert!(
        cx.debug_bounds("delegated-page-session_team_0").is_some(),
        "a branch still pages under its own row"
    );

    // The branch limit refuses a branch by name, and the reader who asked for
    // it is told under that row instead of in a sidebar footer.
    workbench.update(cx, |workbench, cx| {
        workbench
            .delegated_pages
            .remove(&Some(session(0).id.to_string()));
        workbench.delegated_deferred_parent = Some(session(0).id.to_string());
        cx.notify();
    });
    draw(cx);
    assert!(
        cx.debug_bounds("delegated-page-session_team_0").is_some(),
        "the refusal belongs under the row that asked for the branch"
    );
}

/// One root page per background pass, with no button to press.
///
/// The pass used to re-read page one forever, so a tree with more roots than a
/// page kept the cursor set and the sidebar kept offering to load rows that
/// were already on screen. Following the cursor is what retires that row and
/// what puts the ownership metadata behind the later roots in place.
#[gpui::test]
async fn team_root_page_advances_in_the_background_without_a_footer_pager(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, DELEGATED_TREE_PAGE_SIZE + 1);
    let (runtime, _home) = attach_team_runtime(&workbench, cx).await;
    let backend = Arc::new(NativeBackend::new(runtime.clone())).facade();
    workbench.update(cx, |workbench, cx| {
        workbench.backend = Some(backend);
        // The fixture's rows are all ownership roots in the runtime's database,
        // and the root list is what a root's row is drawn from. Adopting it
        // first keeps this test about paging the ownership page rather than
        // about a list that still has to be re-read for rows it never met.
        let mut roots = workbench.sessions.clone();
        roots.extend(workbench.delegated_sessions.values().cloned());
        roots.sort_by(|left, right| left.id.cmp(&right.id));
        workbench.sessions = roots;
        workbench.delegated_sessions.clear();
        workbench.refresh_delegated_sessions(cx);
    });
    let root_page_settled = |workbench: &VibexWorkbench| {
        workbench
            .delegated_pages
            .get(&None)
            .is_some_and(|page| !page.in_flight && !page.session_ids.is_empty())
    };
    cx.condition(&workbench, |workbench, _| root_page_settled(workbench))
        .await;
    workbench.read_with(cx, |workbench, _| {
        let page = &workbench.delegated_pages[&None];
        assert_eq!(page.session_ids.len(), DELEGATED_TREE_PAGE_SIZE);
        assert!(page.next_cursor.is_some(), "one root is still unread");
    });
    // The state the footer used to speak from: one page in hand, one to go.
    draw(cx);
    assert!(
        cx.debug_bounds("delegated-page-roots").is_none(),
        "an unspent root cursor draws no sidebar footer"
    );
    workbench.update(cx, |workbench, cx| workbench.refresh_delegated_sessions(cx));
    cx.condition(&workbench, |workbench, _| {
        root_page_settled(workbench) && workbench.delegated_pages[&None].next_cursor.is_none()
    })
    .await;
    workbench.read_with(cx, |workbench, _| {
        assert_eq!(
            workbench.delegated_pages[&None].session_ids.len(),
            DELEGATED_TREE_PAGE_SIZE + 1,
            "the next pass reads the page the cursor points at"
        );
    });
    cx.update(|_, cx| {
        gpui_tokio::Tokio::spawn(cx, async move { runtime.shutdown().await.unwrap() })
    })
    .await
    .unwrap();
}

#[gpui::test]
fn team_hidden_tabs_materialize_only_the_four_live_conversations(cx: &mut TestAppContext) {
    let (workbench, cx, receiver) = fixture(cx, 64);
    workbench.update(cx, |workbench, cx| {
        group(workbench, 64);
        workbench
            .ui_state
            .sidebar
            .organization
            .group_mut("team")
            .unwrap()
            .apply_layout_preset(SessionGroupLayoutPreset::Columns, None, Some(4));
        workbench.ensure_session_group_views(&PaneHostKey::Group("team".into()), cx);
        workbench.ensure_session_group_views(&PaneHostKey::Group("team".into()), cx);
    });
    let mut loaded = BTreeSet::new();
    for _ in 0..4 {
        let Observed::Timeline(id) = receiver.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("expected a timeline fetch");
        };
        loaded.insert(id);
    }
    assert_eq!(loaded, (0..4).map(|index| session(index).id).collect());
    assert!(receiver.try_recv().is_err());
    cx.run_until_parked();
    workbench.update(cx, |workbench, cx| {
        let group = workbench
            .ui_state
            .sidebar
            .organization
            .group_mut("team")
            .unwrap();
        let pane = group
            .pane_layout
            .tree
            .pane_containing_session(session(63).id.as_str())
            .unwrap();
        group
            .pane_layout
            .tree
            .focus_session(&pane, session(63).id.as_str());
        group.focus_pane(&pane);
        workbench.record_composer_geometry(Some(session(3).id.as_str()), |geometry| {
            geometry.input_bounds = Some(Bounds::new(
                point(px(10.0), px(20.0)),
                size(px(30.0), px(40.0)),
            ));
        });
        workbench.selected_session_id = Some(session(63).id);
        workbench.borrow_session_view(&session(63).id);
        workbench.ensure_session_group_views(&PaneHostKey::Group("team".into()), cx);
        let mut resident: BTreeSet<_> = workbench.session_views.keys().cloned().collect();
        resident.extend(workbench.view_session_id.as_ref().map(ToString::to_string));
        assert_eq!(resident.len(), 4);
        assert!(resident.contains(session(63).id.as_str()));
        assert!(!resident.contains(session(3).id.as_str()));
        assert!(
            !workbench
                .pending_composer_geometries
                .contains_key(session(3).id.as_str())
        );
    });
    let Observed::Timeline(id) = receiver.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("expected lazy tab fetch");
    };
    assert_eq!(id, session(63).id);
}

#[gpui::test]
fn team_view_removal_and_eviction_discard_only_their_composer_measurements(
    cx: &mut TestAppContext,
) {
    let count = AGENT_SESSION_VIEW_CACHE_LIMIT + 2;
    let (workbench, cx, _) = fixture(cx, count);
    workbench.update(cx, |workbench, _| {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(30.0), px(40.0)));
        for index in 0..3 {
            workbench.ensure_session_view(&session(index).id);
            workbench.record_composer_geometry(Some(session(index).id.as_str()), |geometry| {
                geometry.input_bounds = Some(bounds);
            });
        }
        workbench.optimistically_remove_sessions(
            &BTreeSet::from([session(2).id.to_string()]),
            SidebarSessionRemoval::Delete,
        );
        assert!(
            !workbench
                .pending_composer_geometries
                .contains_key(session(2).id.as_str())
        );
        assert!(
            workbench
                .pending_composer_geometries
                .contains_key(session(1).id.as_str())
        );
        for index in 2..count {
            workbench.ensure_session_view(&session(index).id);
        }
        assert!(!workbench.session_views.contains_key(session(1).id.as_str()));
        assert!(
            !workbench
                .pending_composer_geometries
                .contains_key(session(1).id.as_str())
        );
        assert!(
            workbench
                .pending_composer_geometries
                .contains_key(session(0).id.as_str())
        );
        workbench.adopt_composer_geometry();
        assert_eq!(workbench.composer_geometry.input_bounds, Some(bounds));
    });
}

#[gpui::test]
fn team_composer_and_permissions_keep_the_borrowed_panes_session_and_runtime(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 2);
    let mention = VibexUseMention::session(&session(2).id, Some("@Reviewer"));
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            assert!(
                workbench
                    .registered_session(session(2).id.as_str())
                    .is_none()
            );
            workbench.borrow_session_view(&session(1).id);
            workbench.runtime_selection = Some(selection_state("worker-model"));
            let input = workbench.ensure_composer_input(window, cx);
            input.update(cx, |input, cx| {
                input.set_value(
                    composer_content_with_mentions("Ask @Reviewer", std::slice::from_ref(&mention)),
                    window,
                    cx,
                )
            });
            let message = workbench.take_composer_message_remote(window, cx).unwrap();
            assert_eq!(message.session_id, session(1).id);
            assert_eq!(message.desired_runtime.model_id(), Some("worker-model"));
            workbench.dispatch_composer_message_remote(
                message,
                workbench.backend.clone().unwrap(),
                UserMessageDelivery::Prompt,
                window,
                cx,
            );
            workbench.resolve_permission(
                session(1).id,
                RequestId::new().to_string(),
                PermissionResponseKind::Approve,
                None,
                cx,
            );
        })
    });
    let mut sent = None;
    let mut permission = None;
    while sent.is_none() || permission.is_none() {
        match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
            Observed::Message(message) => sent = Some(message),
            Observed::Permission(request) => permission = Some(request),
            Observed::Timeline(_) => {}
            Observed::Delegation(_) => panic!("unexpected delegation"),
        }
    }
    assert_eq!(sent.unwrap().mentions, [mention]);
    assert_eq!(permission.unwrap().session_id, session(1).id);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.selected_session_id.clone()),
        Some(session(0).id)
    );
}

#[gpui::test]
fn team_message_copy_paste_and_inline_edit_preserve_only_selected_references(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 2);
    let mention = VibexUseMention::session(&session(1).id, Some("@Reviewer"));
    let text = "Ask @Reviewer, then @PlainName";
    let clipboard =
        user_message_clipboard_item_with_mentions(text, &[], std::slice::from_ref(&mention));
    let ClipboardEntry::String(value) = &clipboard.entries()[0] else {
        panic!("text clipboard");
    };
    let metadata = value.metadata_json::<VibexMessageClipboard>().unwrap();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            assert!(workbench.add_vibex_message_clipboard_to(metadata, false, window, cx));
            let input = workbench.ensure_composer_input(window, cx);
            assert_eq!(
                composer_mentions(input.read(cx).tokens()),
                std::slice::from_ref(&mention)
            );
            workbench.begin_inline_user_message_edit(
                "turn".into(),
                "row".into(),
                session(0).id,
                1,
                1,
                text.into(),
                Vec::new(),
                vec![mention.clone()],
                window,
                cx,
            );
            assert_eq!(
                composer_mentions(workbench.user_message_edit_input.read(cx).tokens()),
                std::slice::from_ref(&mention)
            );
            let range = workbench.user_message_edit_input.read(cx).tokens()[0].range();
            workbench.user_message_edit_input.update(cx, |input, cx| {
                input.set_selected_range(range, cx);
                input.replace("@PlainName", window, cx);
            });
            assert!(
                composer_mentions(workbench.user_message_edit_input.read(cx).tokens()).is_empty()
            );
        })
    });
}

#[gpui::test]
async fn team_immediate_delegation_keeps_context_and_retries_the_same_gesture(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 2);
    let mention = VibexUseMention::session(&session(1).id, Some("@Reviewer"));
    let option =
        VibexUseRef::new(VibexUseResourceKind::RuntimeOption, "runtime-option-test").as_uri();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let input = workbench.ensure_composer_input(window, cx);
            input.update(cx, |input, cx| {
                input.set_value(
                    composer_content_with_mentions(
                        "Review @Reviewer",
                        std::slice::from_ref(&mention),
                    ),
                    window,
                    cx,
                )
            });
            workbench.add_composer_path_to(
                std::path::Path::new("/team-test/context.md"),
                None,
                false,
                window,
                cx,
            );
            workbench.start_immediate_delegation("codex".into(), option.clone(), window, cx);
            workbench.start_immediate_delegation("codex".into(), option.clone(), window, cx);
        })
    });
    let Observed::Delegation(first) = receiver.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("expected delegation");
    };
    assert_eq!(first.payload.parent_session_id, session(0).id);
    assert_eq!(first.payload.mentions, [mention]);
    assert_eq!(first.payload.attachments.len(), 1);
    assert_eq!(first.payload.context_refs[0].session_id, session(1).id);
    assert!(
        receiver.try_recv().is_err(),
        "a pending gesture cannot be submitted twice"
    );
    cx.condition(&workbench, |workbench, _| {
        !workbench.composer_delegations[session(0).id.as_str()].pending
    })
    .await;
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.start_immediate_delegation("codex".into(), option.clone(), window, cx);
        })
    });
    let Observed::Delegation(retry) = receiver.recv_timeout(Duration::from_secs(5)).unwrap() else {
        panic!("expected retry");
    };
    assert_eq!(first.idempotency_key, retry.idempotency_key);
    cx.condition(&workbench, |workbench, _| {
        !workbench.composer_delegations[session(0).id.as_str()].pending
    })
    .await;
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let input = workbench.ensure_composer_input(window, cx);
            input.update(cx, |input, cx| {
                input.set_value("A different task", window, cx)
            });
            workbench.start_immediate_delegation("codex".into(), option, window, cx);
        })
    });
    let Observed::Delegation(changed) = receiver.recv_timeout(Duration::from_secs(5)).unwrap()
    else {
        panic!("expected changed task");
    };
    assert_ne!(first.idempotency_key, changed.idempotency_key);
}

/// An archive that arrives from another client takes the row off the sidebar.
///
/// The reader's own archive removes the row optimistically and reloads a root
/// list that filters `archived_at_ms IS NULL` in SQL, so the session is gone by
/// construction. A session the TUI archived reaches this workbench through no
/// list at all: it arrives as a live `SessionUpdated` snapshot, which used to be
/// accepted unconditionally and drawn with an "Archived" badge. The snapshot now
/// answers the same visibility question the authoritative list answers, and the
/// row leaves the way a local archive takes it off.
#[gpui::test]
fn an_archive_from_another_client_takes_the_row_off_the_sidebar(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        assert!(
            workbench
                .sessions
                .iter()
                .any(|root| root.id == session(0).id),
            "the fixture should start with the root row on the sidebar"
        );

        let mut archived = session(0);
        archived.state = AgentSessionState::Archived;
        archived.archived_at_ms = Some(42);
        archived.updated_at_ms = 42;
        workbench.apply_desktop_event(DesktopEvent::SessionUpdated(archived), cx);
        assert!(
            !workbench
                .sessions
                .iter()
                .any(|root| root.id == session(0).id),
            "an archived snapshot must take the row off the root list"
        );
        assert!(
            workbench
                .registered_session(session(0).id.as_str())
                .is_none(),
            "the archived row must not be parked as a delegated one either"
        );
        assert!(
            !workbench
                .sidebar_workspace_groups("")
                .iter()
                .flat_map(|group| group.compact_sessions.iter())
                .any(|listed| listed.id == session(0).id),
            "the sidebar must not draw a row the reader archived elsewhere"
        );
        // Archiving is not deleting: no deletion tombstone is involved, because
        // the runtime still holds the session for the archived page to restore.
        assert!(
            !workbench
                .deleted_session_ids
                .contains(session(0).id.as_str())
        );

        // A session the workbench has never met is not parked as a delegated
        // row when the snapshot says it is archived: the unknown branch would
        // otherwise register the row and wake the ownership pass for a session
        // no root list is ever going to carry.
        let unseen = session(7);
        let mut archived_unseen = unseen.clone();
        archived_unseen.state = AgentSessionState::Archived;
        archived_unseen.archived_at_ms = Some(43);
        archived_unseen.updated_at_ms = 43;
        workbench.apply_desktop_event(DesktopEvent::SessionUpdated(archived_unseen), cx);
        assert!(
            workbench.registered_session(unseen.id.as_str()).is_none(),
            "an archived snapshot is not a creation to park and re-read for"
        );

        // The archive is reversible: the snapshot with the archive cleared is
        // not dropped by the visibility rule, so the row the restore puts back
        // reaches the sidebar again.
        workbench.upsert_session_snapshot(session(0));
        assert!(
            workbench
                .sessions
                .iter()
                .any(|root| root.id == session(0).id),
            "a restored snapshot has to be free to put the row back"
        );
        assert!(
            workbench
                .sidebar_workspace_groups("")
                .iter()
                .flat_map(|group| group.compact_sessions.iter())
                .any(|listed| listed.id == session(0).id),
            "the restored row belongs on the sidebar again"
        );
    });
}

/// An archive hides a session row only while its mutation is in flight.
///
/// Archiving is reversible and the restore is authoritative, so the optimistic
/// removal has to end with the mutation it belongs to: an id left behind keeps
/// filtering the restored session out of every authoritative list, and the row
/// never reaches the sidebar.
#[gpui::test]
fn restoring_an_archived_session_puts_its_row_back_on_the_sidebar(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    workbench.update(cx, |workbench, _cx| {
        let archived = BTreeSet::from([session(1).id.to_string()]);
        workbench.optimistically_remove_sessions(&archived, SidebarSessionRemoval::Archive);
        assert!(workbench.session_hidden_from_sidebar(session(1).id.as_str()));
        assert!(
            workbench
                .optimistically_archived_session_ids
                .contains(session(1).id.as_str())
        );
        // A deletion keeps its ids hidden until a load reconciles it; an
        // archive must not, because the runtime still has the session.
        assert!(
            !workbench
                .optimistically_removed_session_ids
                .contains(session(1).id.as_str())
        );
        // A snapshot that arrives while the archive is in flight cannot put the
        // row back.
        workbench.upsert_session_snapshot(session(1));
        assert!(
            !workbench
                .sessions
                .iter()
                .any(|root| root.id == session(1).id)
        );

        // The runtime confirms the archive, and the reader restores it.
        workbench.settle_optimistic_session_archive(&archived);
        assert!(!workbench.session_hidden_from_sidebar(session(1).id.as_str()));
        workbench.upsert_session_snapshot(session(1));
        assert!(
            workbench
                .sessions
                .iter()
                .any(|root| root.id == session(1).id)
        );
        let groups = workbench.sidebar_workspace_groups("");
        assert!(
            groups
                .iter()
                .flat_map(|group| group.compact_sessions.iter())
                .any(|listed| listed.id == session(1).id),
            "the restored session should be back on the sidebar"
        );
    });
}

/// A deletion the runtime confirmed never puts its row back.
///
/// Reads race the deletion: the turn that settled just before it, the poll
/// response and the registry page already in flight all describe the session as
/// it was when they were issued. The client applies them after the runtime has
/// answered, and every one of them used to rebuild the row — which is why a
/// just-deleted session reappeared on the sidebar and had to be deleted twice.
/// The reconciliation reload clears the optimistic marks, so the terminal
/// tombstone is what has to keep the row out afterwards.
#[gpui::test]
fn a_committed_deletion_keeps_its_row_off_the_sidebar(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    workbench.update(cx, |workbench, _cx| {
        let deleted = BTreeSet::from([session(1).id.to_string()]);
        workbench
            .pending_session_deletion_ids
            .extend(deleted.iter().cloned());
        workbench.optimistically_remove_sessions(&deleted, SidebarSessionRemoval::Delete);
        assert!(workbench.session_hidden_from_sidebar(session(1).id.as_str()));

        // The runtime answers, and the reload that follows adopts its list while
        // clearing the optimistic marks.
        workbench.settle_optimistic_session_deletion(&deleted, true);
        workbench.optimistically_removed_session_ids.clear();
        assert!(
            workbench.pending_session_deletion_ids.is_empty(),
            "the settled deletion must not stay pending"
        );
        assert!(workbench.session_hidden_from_sidebar(session(1).id.as_str()));

        // A snapshot and a list read before the deletion still carry the row.
        workbench.upsert_session_snapshot(session(1));
        assert_eq!(
            workbench.filter_hidden_sessions(vec![session(1)]).len(),
            0,
            "an authoritative list must not adopt a session the runtime deleted"
        );
        assert!(
            !workbench
                .sessions
                .iter()
                .any(|root| root.id == session(1).id)
        );
        let groups = workbench.sidebar_workspace_groups("");
        assert!(
            !groups
                .iter()
                .flat_map(|group| group.compact_sessions.iter())
                .any(|listed| listed.id == session(1).id),
            "a deleted session must not come back to the sidebar"
        );

        // A deletion the runtime rejected is only an optimistic removal: the
        // row is restored, and the reader can see that it is still there.
        let refused = BTreeSet::from([session(0).id.to_string()]);
        workbench
            .pending_session_deletion_ids
            .extend(refused.iter().cloned());
        workbench.optimistically_remove_sessions(&refused, SidebarSessionRemoval::Delete);
        workbench.settle_optimistic_session_deletion(&refused, false);
        assert!(!workbench.session_hidden_from_sidebar(session(0).id.as_str()));
        workbench.upsert_session_snapshot(session(0));
        assert!(
            workbench
                .sessions
                .iter()
                .any(|root| root.id == session(0).id),
            "a failed deletion has to put its row back"
        );
    });
}

/// An ownership root the workbench has never met is not a delegated child.
///
/// The root page describes every session without an ownership edge — exactly
/// the set the sidebar's root list draws from — and it can describe a session
/// another client just created while the announcement that names it is still
/// waiting out the event batch. Filing that row among the delegated ones took
/// it off the sidebar *and* registered the session the announcement was about,
/// so the announcement looked like news about a row the workbench already knew:
/// nothing reloaded the list the row was missing from, and the session stayed
/// invisible until some unrelated action happened to reload the overview.
#[gpui::test]
fn team_root_page_never_files_a_navigation_root_as_a_delegated_child(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    workbench.update(cx, |workbench, cx| {
        // A session the page describes without a parent is an ownership root,
        // and the tree page is not the list the sidebar is drawn from: the root
        // list is marked stale so the row arrives from the projection that owns
        // it, rather than being parked as somebody's child.
        let created = session(5);
        workbench.delegated_roots_dirty = false;
        workbench.apply_delegated_page(
            None,
            false,
            SessionTreePage {
                nodes: vec![node(5, None, 0)],
                registry: vec![created.clone()],
                ..Default::default()
            },
            cx,
        );
        assert!(
            !workbench
                .delegated_sessions
                .contains_key(created.id.as_str()),
            "a root owns itself, so the row is nobody's child"
        );
        assert!(
            workbench.delegated_roots_dirty,
            "the list that draws the row is marked stale"
        );
        assert!(
            !workbench.sessions.iter().any(|root| root.id == created.id),
            "the page describes ownership; the root list adds the row"
        );

        // An announcement the workbench could not place parked the snapshot
        // exactly there. The same page is the answer, and it has to take the
        // row back out of the delegated registry.
        let announced = session(6);
        workbench.apply_desktop_event(DesktopEvent::SessionUpdated(announced.clone()), cx);
        assert!(
            workbench
                .delegated_sessions
                .contains_key(announced.id.as_str()),
            "an announced session the workbench cannot place is parked"
        );
        workbench.delegated_roots_dirty = false;
        workbench.apply_delegated_page(
            None,
            false,
            SessionTreePage {
                nodes: vec![node(6, None, 0)],
                registry: vec![announced.clone()],
                ..Default::default()
            },
            cx,
        );
        assert!(
            !workbench
                .delegated_sessions
                .contains_key(announced.id.as_str()),
            "the ownership edge settles what the announcement could not"
        );
        assert!(workbench.delegated_roots_dirty);

        // A child of the page keeps its registry entry: that map is what the
        // branch draws its rows from, and it is not a root list row.
        let parent = session(5).id.to_string();
        let child = session(7);
        workbench.delegated_roots_dirty = false;
        workbench.apply_delegated_page(
            Some(parent),
            false,
            SessionTreePage {
                nodes: vec![node(7, Some(5), 0)],
                registry: vec![child.clone()],
                ..Default::default()
            },
            cx,
        );
        assert!(
            workbench.delegated_sessions.contains_key(child.id.as_str()),
            "a delegated child is registered under its parent"
        );
        assert!(
            !workbench.delegated_roots_dirty,
            "a child is not a row the root list has to be re-read for"
        );

        // A row the workbench is deliberately hiding is not one either: a
        // deletion in flight filters it back out of every read, so re-reading
        // would only be told the same thing until the mutation settles.
        let deleting = session(8);
        workbench
            .pending_session_deletion_ids
            .insert(deleting.id.to_string());
        workbench.delegated_roots_dirty = false;
        workbench.apply_delegated_page(
            None,
            false,
            SessionTreePage {
                nodes: vec![node(8, None, 0)],
                registry: vec![deleting],
                ..Default::default()
            },
            cx,
        );
        assert!(
            !workbench.delegated_roots_dirty,
            "a row a mutation took off the sidebar is not a stale list"
        );

        // A side-chat session is deliberately routed into
        // `side_chat_sessions_by_id` rather than `self.sessions`, so seeing it
        // as an ownership root on the delegated tree page must update its
        // cached snapshot without marking `delegated_roots_dirty` (otherwise
        // local runtimes enter an infinite delegated-tree -> overview reload
        // loop).
        let side_chat = session(9);
        workbench.ui_state.session.side_chat_sessions.insert(
            session(0).id.to_string(),
            side_chat.id.to_string(),
        );
        workbench.delegated_roots_dirty = false;
        workbench.apply_delegated_page(
            None,
            false,
            SessionTreePage {
                nodes: vec![node(9, None, 0)],
                registry: vec![side_chat.clone()],
                ..Default::default()
            },
            cx,
        );
        assert!(
            !workbench.delegated_roots_dirty,
            "a side-chat root must not mark delegated_roots_dirty or trigger an overview reload spin loop"
        );
        assert_eq!(
            workbench
                .side_chat_sessions_by_id
                .get(side_chat.id.as_str()),
            Some(&side_chat),
            "side-chat snapshot metadata should still be refreshed in side_chat_sessions_by_id"
        );
    });
}

#[gpui::test]
fn apply_loaded_ui_state_evicts_side_chat_sessions_from_sidebar_and_publishes_ids(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    workbench.update(cx, |workbench, cx| {
        let main = session(0);
        let side_chat = session(10);
        workbench.sessions = vec![main.clone(), side_chat.clone()];
        workbench
            .sidebar_mirrors
            .upsert(crate::sidebar_mirror::RuntimeSidebarMirror {
                runtime_id: "remote-dev-home".to_string(),
                display_name: "dev-home".to_string(),
                is_live: true,
                synced_at_ms: Some(1),
                projects: Vec::new(),
                workspaces: Vec::new(),
                sessions: vec![
                    crate::sidebar_mirror::SidebarSessionMirror::from_session(&main),
                    crate::sidebar_mirror::SidebarSessionMirror::from_session(&side_chat),
                ],
                session_groups: Vec::new(),
                organization: None,
                attention_session_ids: BTreeSet::new(),
                running_session_count: 0,
                bot_managed_sessions: BTreeMap::new(),
                bot_created_session_ids: BTreeSet::new(),
            });

        let mut persisted = DesktopUiStateV1::default();
        persisted.session.side_chat_sessions.insert(
            main.id.as_str().to_string(),
            side_chat.id.as_str().to_string(),
        );

        workbench.apply_loaded_ui_state(persisted, cx);

        assert!(
            workbench
                .sessions
                .iter()
                .all(|item| item.id != side_chat.id),
            "side chat must be evicted from desktop sidebar sessions when UI state hydrates"
        );
        assert_eq!(
            workbench
                .side_chat_sessions_by_id
                .get(side_chat.id.as_str()),
            Some(&side_chat)
        );
        let mirror = workbench
            .sidebar_mirrors
            .get("remote-dev-home")
            .expect("remote mirror should remain registered");
        assert!(
            mirror.sessions.iter().all(|item| item.id != side_chat.id),
            "side chat must be stripped from cached sidebar mirrors"
        );
        assert!(
            workbench
                .sidebar_organization_view()
                .side_chat_session_ids
                .contains(side_chat.id.as_str()),
            "sidebar organization view should advertise side-chat ids to mirrors and mobile"
        );
    });
}

#[gpui::test]
fn remote_sidebar_organization_evicts_side_chats_and_tracks_parents_without_polluting_local_state(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    workbench.update(cx, |workbench, _cx| {
        let main = session(0);
        let side_with_parent = session(12);
        let side_id_only = session(13);
        workbench.sessions = vec![main.clone(), side_with_parent.clone(), side_id_only.clone()];
        workbench
            .sidebar_mirrors
            .upsert(crate::sidebar_mirror::RuntimeSidebarMirror {
                runtime_id: "remote-dev-home".to_string(),
                display_name: "dev-home".to_string(),
                is_live: true,
                synced_at_ms: Some(1),
                projects: Vec::new(),
                workspaces: Vec::new(),
                sessions: vec![
                    crate::sidebar_mirror::SidebarSessionMirror::from_session(&main),
                    crate::sidebar_mirror::SidebarSessionMirror::from_session(&side_with_parent),
                    crate::sidebar_mirror::SidebarSessionMirror::from_session(&side_id_only),
                ],
                session_groups: Vec::new(),
                organization: None,
                attention_session_ids: BTreeSet::new(),
                running_session_count: 0,
                bot_managed_sessions: BTreeMap::new(),
                bot_created_session_ids: BTreeSet::new(),
            });

        let mut snapshot = vibex_core::RemoteSidebarOrganizationSnapshot {
            revision: 7,
            ..Default::default()
        };
        snapshot
            .side_chat_session_ids
            .push(side_id_only.id.as_str().to_string());
        snapshot.side_chat_parents.insert(
            side_with_parent.id.as_str().to_string(),
            main.id.as_str().to_string(),
        );

        workbench.apply_remote_sidebar_organization_snapshot(&snapshot);

        assert_eq!(
            workbench
                .sessions
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>(),
            vec![main.id.clone()],
            "remote side chats advertised by sidebar_organization must be evicted from desktop sessions"
        );
        assert_eq!(
            workbench
                .side_chat_sessions_by_id
                .get(side_with_parent.id.as_str()),
            Some(&side_with_parent)
        );
        assert_eq!(
            workbench
                .side_chat_sessions_by_id
                .get(side_id_only.id.as_str()),
            Some(&side_id_only)
        );
        assert_eq!(
            workbench.side_chat_session_id_for(main.id.as_str()),
            Some(side_with_parent.id.as_str().to_string()),
            "remote parent mapping must resolve existing side chats so desktop reuses them and shows badges"
        );
        assert!(
            workbench.ui_state.session.side_chat_sessions.is_empty(),
            "remote side-chat links must not pollute local desktop-ui-state.json"
        );
        let mirror = workbench
            .sidebar_mirrors
            .get("remote-dev-home")
            .expect("remote mirror should remain registered");
        assert!(
            mirror
                .sessions
                .iter()
                .all(|item| item.id != side_with_parent.id && item.id != side_id_only.id),
            "remote side chats must be stripped from sidebar mirrors"
        );
    });
}

#[gpui::test]
fn side_chat_companion_is_isolated_from_main_session_companion(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        cx.set_reduce_motion(false);
        workbench.update(cx, |workbench, cx| {
            let main = session(0);
            let mut side_chat = session(11);
            side_chat.state = AgentSessionState::Running;
            let main_id = main.id.clone();
            let side_id = side_chat.id.clone();

            workbench.sessions = vec![main];
            workbench.selected_session_id = Some(main_id.clone());
            workbench.ui_state.session.side_chat_sessions.insert(
                main_id.as_str().to_string(),
                side_id.as_str().to_string(),
            );
            workbench
                .side_chat_sessions_by_id
                .insert(side_id.as_str().to_string(), side_chat);
            let _ = workbench.ui_state.arena.unlock("codex");

            // Give both main (Idle) and side chat (Running) the same unlocked Agent.
            workbench.borrow_session_view(&main_id);
            workbench.agent_loading = false;
            workbench.timeline.session_id = Some(main_id.clone());
            workbench.runtime_selection = Some(selection_state("gpt-5"));
            workbench.with_session_view(&side_id, |this| {
                this.agent_loading = false;
                this.timeline.session_id = Some(side_id.clone());
                this.runtime_selection = Some(selection_state("gpt-5"));
            });

            // Simulate repeated alternating frames between main chat (Idle) and
            // side chat (Running). Previously both shared `self.session_companion`,
            // causing main chat to show a leaving companion and resetting side
            // chat back to its entrance animation every frame.
            let mut side_companion_id = None;
            for _ in 0..3 {
                let main_snapshot =
                    workbench.with_session_view_for_render(Some(&main_id), |this| {
                        this.sync_composer_shell_snapshot(true, window, cx)
                    });
                assert!(
                    main_snapshot.floating_companion.is_none(),
                    "idle main chat must not display the Boss patrol while only side chat is running"
                );

                let side_snapshot =
                    workbench.with_session_view_for_render(Some(&side_id), |this| {
                        this.sync_composer_shell_snapshot(true, window, cx)
                    });
                let floating = side_snapshot
                    .floating_companion
                    .expect("running side chat must mount its own Boss patrol lane");
                assert_ne!(
                    floating.companion.entity_id(),
                    workbench.session_companion.entity_id(),
                    "side chat must use a dedicated Companion entity isolated from main chat"
                );
                if let Some(prev_id) = side_companion_id {
                    assert_eq!(floating.companion.entity_id(), prev_id);
                } else {
                    side_companion_id = Some(floating.companion.entity_id());
                }
            }

            // Re-checking main chat after side chat is roaming must still keep
            // main chat idle without disturbing side chat's companion mirror.
            let main_after = workbench.with_session_view_for_render(Some(&main_id), |this| {
                this.sync_composer_shell_snapshot(true, window, cx)
            });
            assert!(main_after.floating_companion.is_none());
            let side_slot = workbench
                .secondary_session_companions
                .get(side_id.as_str())
                .expect("side chat companion slot should exist");
            assert!(
                side_slot.lane_mirror.visible_lane_height(false).is_some(),
                "side chat companion must stay roaming after main chat renders"
            );
        });
    });
}

#[gpui::test]
fn sidebar_side_chat_status_reflects_running_needs_input_error_unread_and_idle(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    workbench.update(cx, |workbench, cx| {
        let main = session(0);
        let other = session(12);
        let mut side_chat = session(13);
        let main_id = main.id.clone();
        let side_id = side_chat.id.clone();

        assert!(
            workbench
                .side_chat_sidebar_status(other.id.as_str())
                .is_none(),
            "sessions without a side chat should not render a side-chat status"
        );
        assert!(
            workbench
                .render_sidebar_side_chat_badge(&other.id, cx)
                .is_none()
        );

        workbench
            .ui_state
            .session
            .side_chat_sessions
            .insert(main_id.as_str().to_string(), side_id.as_str().to_string());
        workbench
            .side_chat_sessions_by_id
            .insert(side_id.as_str().to_string(), side_chat.clone());

        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((side_id.as_str().to_string(), AgentSessionState::Idle, false))
        );
        assert!(
            workbench
                .render_sidebar_side_chat_badge(&main_id, cx)
                .is_some()
        );

        // Merely opening a side chat pre-warms its deferred runtime in
        // `Initializing` before the user sends any message; the sidebar badge
        // must remain Idle (not Running or Unread) until a turn is actually
        // dispatched.
        side_chat.state = AgentSessionState::Initializing;
        workbench
            .side_chat_sessions_by_id
            .insert(side_id.as_str().to_string(), side_chat.clone());
        workbench
            .unread_agent_completion_session_ids
            .insert(side_id.as_str().to_string());
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((side_id.as_str().to_string(), AgentSessionState::Idle, false))
        );
        workbench
            .unread_agent_completion_session_ids
            .remove(side_id.as_str());

        // Sending a message while the side chat is still initializing
        // immediately surfaces Running via the optimistic local turn flag.
        workbench.set_session_turn_pending(&side_id, true);
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((
                side_id.as_str().to_string(),
                AgentSessionState::Running,
                false
            ))
        );
        workbench.set_session_turn_pending(&side_id, false);

        // Once deferred initialization commits a binding and emits
        // `DesktopEvent::RuntimeSelection(Ready)`, the non-selected side chat
        // updates its SessionView selection and converges its cached session
        // state from `Initializing` to `Idle`.
        workbench.selected_session_id = Some(main_id.clone());
        workbench.ensure_session_view(&side_id);
        let mut ready_state = selection_state("gpt-5");
        ready_state.current_binding_id = Some(vibex_core::RuntimeBindingId::new());
        let _ = workbench.apply_desktop_event(
            DesktopEvent::RuntimeSelection(vibex_core::AgentSessionRuntimeSelectionEvent {
                session_id: side_id.clone(),
                state: ready_state.clone(),
                event: None,
            }),
            cx,
        );
        assert_eq!(
            workbench
                .side_chat_sessions_by_id
                .get(side_id.as_str())
                .map(|s| s.state),
            Some(AgentSessionState::Idle)
        );
        assert_eq!(
            workbench
                .session_views
                .get(side_id.as_str())
                .and_then(|view| view.runtime_selection.as_ref()),
            Some(&ready_state)
        );

        // Running side chat surfaces as Running even when main chat is Idle.
        side_chat.state = AgentSessionState::Running;
        workbench
            .side_chat_sessions_by_id
            .insert(side_id.as_str().to_string(), side_chat.clone());
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((
                side_id.as_str().to_string(),
                AgentSessionState::Running,
                false
            ))
        );

        // NeedsInput outranks Running when a permission/question is pending.
        workbench
            .pending_user_request_ids
            .entry(side_id.as_str().to_string())
            .or_default()
            .insert("req-1".to_string());
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((
                side_id.as_str().to_string(),
                AgentSessionState::NeedsInput,
                false
            ))
        );
        workbench.pending_user_request_ids.remove(side_id.as_str());

        // Error state is preserved on the parent row badge.
        side_chat.state = AgentSessionState::Error;
        workbench
            .side_chat_sessions_by_id
            .insert(side_id.as_str().to_string(), side_chat.clone());
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((
                side_id.as_str().to_string(),
                AgentSessionState::Error,
                false
            ))
        );

        // Settled unread reply shows unread while hidden, and clears when visible.
        side_chat.state = AgentSessionState::Idle;
        workbench
            .side_chat_sessions_by_id
            .insert(side_id.as_str().to_string(), side_chat);
        workbench
            .unread_agent_completion_session_ids
            .insert(side_id.as_str().to_string());
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((side_id.as_str().to_string(), AgentSessionState::Idle, true))
        );

        workbench.ui_state.workbench.preview_visible = true;
        workbench.last_visibility.preview_docked = true;
        workbench
            .code_active_side_chat_session_ids
            .borrow_mut()
            .insert(side_id.as_str().to_string());
        assert_eq!(
            workbench.side_chat_sidebar_status(main_id.as_str()),
            Some((side_id.as_str().to_string(), AgentSessionState::Idle, false))
        );
    });
}

#[gpui::test]
fn clicking_side_chat_mention_opens_right_panel_and_blocks_nesting(cx: &mut TestAppContext) {
    let main_a = session(0);
    let main_b = session(14);
    let mut side_chat = session(15);
    side_chat.title = "侧聊".to_string();
    let main_a_id = main_a.id.clone();
    let main_b_id = main_b.id.clone();
    let side_id = side_chat.id.clone();

    let (workbench, vcx, _) = fixture(cx, 1);
    vcx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.sessions = vec![main_a.clone(), main_b];
            workbench.selected_session_id = Some(main_a_id.clone());
            workbench
                .ui_state
                .session
                .side_chat_sessions
                .insert(main_a_id.as_str().to_string(), side_id.as_str().to_string());
            workbench
                .side_chat_sessions_by_id
                .insert(side_id.as_str().to_string(), side_chat.clone());
            workbench.ui_state.workbench.preview_visible = false;

            // Clicking a `@侧聊` session mention chip inside main_a opens the
            // right-panel Side Chat tab instead of replacing the main session.
            let token = vibex_ui::inline_token::InlineToken {
                kind: vibex_ui::inline_token::InlineTokenKind::Session,
                label: "侧聊".to_string(),
                target: format!("vibex://session/{}", side_id.as_str()),
                raw: "@侧聊".to_string(),
                agent_identity: None,
            };
            workbench.activate_inline_token(token.clone(), window, cx);
            assert_eq!(
                workbench.selected_session_id.as_ref(),
                Some(&main_a_id),
                "clicking a side-chat mention must keep the parent main session selected"
            );
            assert!(
                workbench.ui_state.workbench.preview_visible,
                "clicking a side-chat mention should reveal the right editor panel"
            );
            assert!(
                workbench
                    .code_active_side_chat_session_ids
                    .borrow()
                    .contains(side_id.as_str()),
                "clicking a side-chat mention should open the side chat tab in the right panel"
            );

            // Clicking the same side-chat mention from a different main session
            // navigates the main column to its parent main_a (never to side_chat)
            // and opens the side chat tab in the right panel.
            workbench.selected_session_id = Some(main_b_id);
            workbench.ui_state.workbench.preview_visible = false;
            workbench.activate_inline_token(token, window, cx);
            assert_eq!(
                workbench.selected_session_id.as_ref(),
                Some(&main_a_id),
                "navigating to a side-chat reference from another session must select its parent"
            );
            assert!(workbench.ui_state.workbench.preview_visible);
            assert!(
                workbench
                    .code_active_side_chat_session_ids
                    .borrow()
                    .contains(side_id.as_str())
            );

            // Side chats must never join an ad-hoc main split pane.
            assert!(!workbench.session_can_join_ad_hoc_split(side_id.as_str()));
        });
    });

    // Restoring a persisted state that accidentally saved the side-chat
    // id as `selected_session_id` heals back to its parent main session.
    // Run on a cold workbench before a runtime workspace is attached to
    // `code_workbench`.
    let (restored_workbench, vcx, _) = fixture(cx, 1);
    vcx.update(|_, cx| {
        restored_workbench.update(cx, |workbench, cx| {
            workbench.sessions = vec![main_a];
            workbench
                .side_chat_sessions_by_id
                .insert(side_id.as_str().to_string(), side_chat);
            let mut persisted = DesktopUiStateV1::default();
            persisted.workbench.selected_session_id = Some(side_id.as_str().to_string());
            persisted
                .session
                .side_chat_sessions
                .insert(main_a_id.as_str().to_string(), side_id.as_str().to_string());
            workbench.apply_loaded_ui_state(persisted, cx);
            assert_eq!(
                workbench.selected_session_id.as_ref(),
                Some(&main_a_id),
                "persisted side-chat selection should heal to its parent main session"
            );
        });
    });
}

#[gpui::test]
fn composer_side_chat_suggestion_remembers_parent_and_routes_token_clicks_to_right_panel(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let mut main_a = session(0);
            main_a.title = "修复打开侧聊时轮次预览条抽搐问题".to_string();
            let main_b = session(14);
            let side_id = session(15).id;
            let main_a_id = main_a.id.clone();
            let main_b_id = main_b.id.clone();

            workbench.sessions = vec![main_a, main_b];
            workbench.selected_session_id = Some(main_b_id);
            workbench.ui_state.workbench.preview_visible = false;

            let suggestion = vibex_core::AgentCommandEntry {
                id: format!("reference:session:{}", side_id.as_str()),
                trigger: vibex_core::AgentCommandTrigger::Mention,
                source_kind: vibex_core::AgentCommandSourceKind::Reference,
                label: "@侧聊 · 修复打开侧聊时…".to_string(),
                description: Some("antigravity".to_string()),
                insertion_text: "@侧聊 · 修复打开侧聊时… ".to_string(),
                command_name: None,
                provider_kind: Some(vibex_core::ProviderKind::Acp),
                prompt_id: None,
                skill_id: None,
                reference_path: None,
                selection_behavior: vibex_core::AgentCommandSelectionBehavior::Insert,
                execution_behavior: vibex_core::AgentCommandExecutionBehavior::None,
                destructive: false,
                metadata: vec![
                    vibex_core::ProviderBindingMetadata {
                        key: vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY.to_string(),
                        value: format!("vibex://session/{}", side_id.as_str()),
                    },
                    vibex_core::ProviderBindingMetadata {
                        key: vibex_desktop_runtime::COMPOSER_SESSION_SIDE_CHAT_PARENT_ID_KEY
                            .to_string(),
                        value: main_a_id.as_str().to_string(),
                    },
                    vibex_core::ProviderBindingMetadata {
                        key: vibex_desktop_runtime::COMPOSER_SESSION_SIDE_CHAT_PARENT_TITLE_KEY
                            .to_string(),
                        value: "修复打开侧聊时轮次预览条抽搐问题".to_string(),
                    },
                ],
            };

            assert_eq!(
                composer_suggestion_side_chat_display(&suggestion),
                Some((
                    "侧聊".to_string(),
                    Some("修复打开侧聊时轮次预览条抽搐问题".to_string())
                ))
            );

            // Recording the suggestion's metadata teaches the workbench about the
            // side chat's parent before local UI state has ever opened it.
            workbench.remember_side_chat_parent_from_entry(&suggestion);
            assert!(workbench.is_side_chat_session_id(side_id.as_str()));
            assert_eq!(
                workbench.side_chat_parent_session_id(&side_id),
                Some(main_a_id.clone())
            );
            assert_eq!(
                workbench
                    .known_side_chat_parents()
                    .get(side_id.as_str())
                    .map(String::as_str),
                Some(main_a_id.as_str())
            );

            // Clicking the composer token chip directly navigates to parent
            // main_a and opens the side chat in the right panel (never mounting
            // the side chat as `selected_session_id`).
            let token_id =
                VibexUseMention::session(&side_id, Some("@侧聊 · 修复打开侧聊时…")).encode();
            workbench.open_composer_token_reference(&token_id, window, cx);
            assert_eq!(
                workbench.selected_session_id.as_ref(),
                Some(&main_a_id),
                "clicking a composer side-chat chip should navigate to its parent main session"
            );
            assert!(workbench.ui_state.workbench.preview_visible);
            assert!(
                workbench
                    .code_active_side_chat_session_ids
                    .borrow()
                    .contains(side_id.as_str())
            );
        });
    });
}

/// A fanout gap re-reads the list it may have dropped a row from.
///
/// The creation announcement rides the fanout stream, and no later event names
/// the row it announced: a receiver that lagged past it lost the only notice
/// the sidebar would have drawn, and the notification the timeline still
/// raised left the reader looking at a session that was not in the list. A
/// timeline gap is answered on the timeline it was seen on and is not a reason
/// to re-read the session list.
#[gpui::test]
fn team_fanout_gap_reloads_the_session_list(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    workbench.update(cx, |workbench, cx| {
        let before = workbench.agent_overview_generation;
        workbench.apply_desktop_event(
            DesktopEvent::Lagged {
                stream: DesktopEventStream::Fanout,
                skipped: 2,
                refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Fanout),
            },
            cx,
        );
        assert_eq!(
            workbench.agent_overview_generation,
            before.wrapping_add(1),
            "a creation the fanout dropped is only found in the root list"
        );

        let before = workbench.agent_overview_generation;
        workbench.apply_desktop_event(
            DesktopEvent::Lagged {
                stream: DesktopEventStream::Timeline,
                skipped: 2,
                refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Timeline),
            },
            cx,
        );
        assert_eq!(
            workbench.agent_overview_generation, before,
            "a timeline gap is answered by the timeline"
        );

        // A remote authority's sidebar domain reports the same gap, and the
        // invalidation the gap swallowed is the creation's only notice: the
        // mapped event has to re-read the list it staled.
        let before = workbench.agent_overview_generation;
        let gap = map_backend_event(BackendEvent::Lagged {
            stream: BackendEventStream::Fanout,
            skipped: 0,
            refetch: vibex_backend::BackendRefetch {
                session_id: None,
                timeline: false,
                runtime: false,
                runtime_selection: false,
                projection: Some(BackendProjection::Sidebar),
            },
            observed_live: true,
        })
        .expect("a lagged fan-out is a desktop event");
        workbench.apply_desktop_event(gap, cx);
        assert_eq!(
            workbench.agent_overview_generation,
            before.wrapping_add(1),
            "a sidebar gap is a creation the list has to be re-read for"
        );
    });
}

/// A remote authority's sidebar invalidation is a creation's only notice.
///
/// The authority fans the committed snapshot out to the clients that share its
/// event stream and publishes this projection invalidation for the clients that
/// do not, so a client driving a paired runtime draws a session created
/// elsewhere only because it re-read the list on this event. The invalidation
/// has no desktop twin, so it is recognized before the mapping that would drop
/// it as an event with nothing to apply.
#[test]
fn a_remote_sidebar_invalidation_is_recognized() {
    assert!(backend_event_invalidates_sidebar(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Sidebar)
    ));
    assert!(!backend_event_invalidates_sidebar(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Management)
    ));
    assert!(!backend_event_invalidates_sidebar(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Usage)
    ));
}

/// One timeline row for a verdict test: the loader only reads `kind`, `source`,
/// and the payload, so the rest is filled with the defaults an append would use.
fn timeline_row(
    session_id: &VibexSessionId,
    sequence: i64,
    source: TimelineSource,
    payload: TimelinePayload,
) -> TimelineItem {
    TimelineItem {
        id: TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: sequence,
        source,
        kind: payload.kind(),
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload,
    }
}

/// A timeline page that ends mid-turn may not pin an "abnormal stop" verdict.
///
/// The load paths read a turn-window page, so the final answer that proves a
/// normal completion is routinely cut off with the rows below it. Caching that
/// reading against the session's settled revision latches a verdict no later
/// event can revise, which is exactly what keeps an auto-send in the pre-send
/// queue from ever leaving after the turn ended normally.
#[gpui::test]
fn a_loaded_page_never_pins_an_unconfirmed_stop_to_a_settled_revision(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            let revision = session(0).updated_at_ms;
            // The page ends mid-turn: the answer is not in this window.
            let items = vec![timeline_row(
                &session_id,
                1,
                TimelineSource::User,
                TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "do the work".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            )];
            assert_eq!(authoritative_loaded_turn_status(&items), None);
            workbench.cache_auto_continue_turn_status(&session_id, revision, None, cx);
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
            // An unjudged timeline load must NOT look like a confirmed-empty
            // session: automatic dispatch waits and probes instead of firing.
            assert!(
                !workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "an unjudged loaded page must not release a queued auto-send"
            );
            assert_eq!(
                workbench.composer_queue.len(),
                1,
                "queued message must remain held until a normal completion verdict arrives"
            );
            // The head leaves once the authority's probe answers normally.
            workbench.cache_auto_continue_turn_status(&session_id, revision, Some(true), cx);
            assert!(
                workbench
                    .cached_auto_continue_turn_status(&session_id, revision)
                    .is_some_and(|status| status.ended_normally == Some(true)),
                "a normal completion is the only verdict the queue may act on"
            );
            assert!(
                workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "a confirmed normal completion releases the queued auto-send"
            );
            assert!(workbench.composer_queue.is_empty());
        });
    });
}

/// After Vibex exits mid-turn and restarts, `recover_interrupted_sessions`
/// leaves the session in `Error` with an interrupted-turn error item. A
/// restored pre-send queue entry must NOT auto-dispatch — even after the
/// startup timeline load caches an unjudged `None`, even if the probe budget is
/// exhausted, and even for a due scheduled entry. Instead, auto-continue
/// recovers the interrupted turn first, and the queued entry only auto-sends
/// once that recovered turn finishes normally (or when the user manually sends
/// it).
#[gpui::test]
fn interrupted_session_on_restart_recovers_before_dispatching_restored_queue(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    let restart_revision = session(0).updated_at_ms + 50;
    let now = unix_timestamp_ms();
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            // Simulate restart recovery: the running turn was interrupted when
            // Vibex exited and is now in `Error`.
            let mut interrupted = session(0);
            interrupted.state = AgentSessionState::Error;
            interrupted.updated_at_ms = restart_revision;
            workbench.upsert_session_snapshot(interrupted);
            workbench
                .auto_continue_session_ids
                .insert(session_id.as_str().to_string());

            // 1. Startup timeline load sees the interrupted Error item and
            // caches an unjudged `None` via `authoritative_loaded_turn_status`.
            let interrupted_items = vec![
                timeline_row(
                    &session_id,
                    1,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                        text: "finish previous work".into(),
                        attachments: Vec::new(),
                        ..Default::default()
                    }),
                ),
                timeline_row(
                    &session_id,
                    2,
                    TimelineSource::Provider,
                    TimelinePayload::Error(vibex_core::TimelineErrorPayload {
                        code: "agent_turn_recovered_after_restart".into(),
                        message: "Agent session was interrupted before the provider turn completed"
                            .into(),
                        recoverable: true,
                    }),
                ),
            ];
            assert_eq!(authoritative_loaded_turn_status(&interrupted_items), None);
            workbench.cache_auto_continue_turn_status(&session_id, restart_revision, None, cx);

            // Restore an ordinary queued message: must NOT auto-send.
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
            assert!(
                !workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "restored queued message must not auto-send after startup load on an interrupted session"
            );
            assert_eq!(workbench.composer_queue.len(), 1);

            // 2. Even if probe attempts are exhausted on an Error session, it
            // must still refuse to auto-dispatch.
            workbench.auto_continue_probe_tasks.remove(session_id.as_str());
            workbench.auto_continue_probe_attempts.insert(
                session_id.to_string(),
                AutoContinueProbeAttempt {
                    session_updated_at_ms: restart_revision,
                    attempted_at: Instant::now() - AUTO_CONTINUE_PROBE_RETRY_BACKOFF,
                    attempts: AUTO_CONTINUE_PROBE_MAX_ATTEMPTS,
                },
            );
            assert!(
                !workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "an Error session with no obtainable probe verdict must still hold its queued message"
            );
            assert_eq!(workbench.composer_queue.len(), 1);

            // 3. A due scheduled message on the interrupted Error session also
            // waits behind recovery rather than overtaking it.
            workbench.composer_queue =
                vec![head_queue_message(2, &session_id, Some(now - 1_000))];
            assert!(
                !workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::Automatic,
                    window,
                    cx,
                ),
                "a due scheduled message must wait for an interrupted Error session to recover"
            );
            assert_eq!(workbench.composer_queue.len(), 1);

            // 4. Authoritative probe confirms the interrupted turn did not end
            // normally -> auto-continue arms its recovery countdown while the
            // queued message remains held.
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
            workbench.cache_auto_continue_turn_status_with_cancellation(
                &session_id,
                restart_revision,
                Some(false),
                false,
                cx,
            );
            assert!(
                workbench
                    .auto_continue_countdowns
                    .contains_key(session_id.as_str()),
                "auto-continue must arm recovery for the interrupted turn instead of being preempted"
            );
            assert!(
                !workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::AfterCompletion,
                    window,
                    cx,
                ),
                "queued message stays held while the interrupted turn is waiting to recover"
            );
            assert_eq!(workbench.composer_queue.len(), 1);

            // 5. The interrupted turn resumes (`Running`) and completes
            // normally (`Idle`, `ended_normally == Some(true)`).
            let mut running = session(0);
            running.state = AgentSessionState::Running;
            running.updated_at_ms = restart_revision + 10;
            workbench.upsert_session_snapshot(running);
            assert!(!workbench.maybe_dispatch_next_composer_queue_message(
                None,
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            ));

            let mut recovered = session(0);
            recovered.state = AgentSessionState::Idle;
            recovered.updated_at_ms = restart_revision + 20;
            workbench.upsert_session_snapshot(recovered);
            workbench.cache_auto_continue_turn_status(
                &session_id,
                restart_revision + 20,
                Some(true),
                cx,
            );
            assert!(
                workbench.maybe_dispatch_next_composer_queue_message(
                    None,
                    ComposerQueueDispatchBehavior::AfterCompletion,
                    window,
                    cx,
                ),
                "queued message auto-dispatches once the recovered turn completes normally"
            );
            assert!(workbench.composer_queue.is_empty());

            // 6. Manual user send (`ForceNext`) still sends immediately even on
            // an interrupted Error session.
            let mut interrupted_again = session(0);
            interrupted_again.state = AgentSessionState::Error;
            interrupted_again.updated_at_ms = restart_revision + 30;
            workbench.upsert_session_snapshot(interrupted_again);
            workbench.cache_auto_continue_turn_status(
                &session_id,
                restart_revision + 30,
                Some(false),
                cx,
            );
            workbench.composer_queue = vec![head_queue_message(3, &session_id, None)];
            assert!(
                workbench.maybe_dispatch_next_composer_queue_message(
                    Some(&session_id),
                    ComposerQueueDispatchBehavior::ForceNext,
                    window,
                    cx,
                ),
                "manual user send must still dispatch on an interrupted session"
            );
            assert!(workbench.composer_queue.is_empty());
        });
    });
}

/// A normal completion the page fully contains is still cached as `true`.
#[test]
fn a_loaded_page_caches_the_normal_completion_it_can_see() {
    let session_id = VibexSessionId::new();
    let items = vec![
        timeline_row(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: "do the work".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        ),
        timeline_row(
            &session_id,
            2,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
        ),
    ];
    assert_eq!(authoritative_loaded_turn_status(&items), Some(true));
}

/// A page that ends mid-turn leaves the answer and the reader alone.
///
/// The selected session is loaded as soon as the desktop starts, and that read
/// is what an unfinished restored turn reaches first. The page it returns
/// routinely ends mid-turn, so it carries no verdict. Caching that reading used
/// to overwrite the verdict a probe had already supplied for the same revision
/// and cancel the probe still running for it — after recording the attempt, so
/// the sync believed an answer was on its way while nothing was coming. The
/// countdown was therefore missing for exactly the session the reader had
/// selected, and only appeared after a reselect loaded the page once more.
#[gpui::test]
fn a_loaded_page_with_no_verdict_keeps_the_verdict_and_the_probe(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            let revision = session(0).updated_at_ms;
            // The authority already judged the revision, and a probe for it is
            // still running: a load that cannot judge it may not displace
            // either.
            workbench.cache_auto_continue_turn_status(&session_id, revision, Some(false), cx);
            workbench.auto_continue_probe_tasks.insert(
                session_id.to_string(),
                AutoContinueProbeTask {
                    session_updated_at_ms: revision,
                    _task: cx.spawn(async move |_, _| std::future::pending::<()>().await),
                },
            );
            assert!(
                !workbench.cache_auto_continue_turn_status(&session_id, revision, None, cx),
                "an unjudged reading changes nothing"
            );
            assert_eq!(
                workbench
                    .cached_auto_continue_turn_status(&session_id, revision)
                    .map(|status| status.ended_normally),
                Some(Some(false)),
                "a page without a verdict may not erase the one the probe gave"
            );
            assert!(
                workbench
                    .auto_continue_probe_tasks
                    .contains_key(session_id.as_str()),
                "the probe is the only reader left that can judge the revision"
            );

            // A verdict still settles the revision and retires that probe.
            assert!(workbench.cache_auto_continue_turn_status(
                &session_id,
                revision,
                Some(true),
                cx
            ));
            assert_eq!(
                workbench
                    .cached_auto_continue_turn_status(&session_id, revision)
                    .map(|status| status.ended_normally),
                Some(Some(true))
            );
            assert!(
                !workbench
                    .auto_continue_probe_tasks
                    .contains_key(session_id.as_str()),
                "a settled revision needs no further probe"
            );
        });
    });
}

/// An unjudged load answer does not strand the countdown of an enabled session.
///
/// This is the reported shape end to end: the session is enabled, its restored
/// turn is unfinished, and the load answers for the current revision with no
/// verdict. The countdown must not be cancelled by that answer, and the probe
/// whose result would start it must not be cancelled with it.
#[gpui::test]
fn an_unjudged_load_answer_leaves_an_enabled_session_counting(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            let session_id = session(0).id.clone();
            let revision = session(0).updated_at_ms;
            workbench
                .auto_continue_session_ids
                .insert(session_id.to_string());
            // A probe was asked for the revision and is waiting on the
            // authority; meanwhile the startup load answers without a verdict.
            workbench.auto_continue_probe_tasks.insert(
                session_id.to_string(),
                AutoContinueProbeTask {
                    session_updated_at_ms: revision,
                    _task: cx.spawn(async move |_, _| std::future::pending::<()>().await),
                },
            );
            workbench.record_auto_continue_probe_attempt(&session_id, revision);
            workbench.cache_auto_continue_turn_status(&session_id, revision, None, cx);
            assert!(
                workbench
                    .auto_continue_probe_tasks
                    .contains_key(session_id.as_str()),
                "the answer that would start the countdown is still on its way"
            );
            // The probe answering normally settles the same revision, which is
            // what starts the countdown.
            workbench.cache_auto_continue_turn_status(&session_id, revision, Some(false), cx);
            assert!(
                workbench
                    .auto_continue_countdowns
                    .contains_key(session_id.as_str()),
                "the restored unfinished turn counts down once it is judged"
            );
        });
    });
}

/// An authoritative whole-list read wakes a queue waiting on a settled row.
///
/// A client that draws the sidebar projection never sees the per-session
/// snapshot the queue was waiting on, so the settle reaches it only through the
/// list. The replaced row has a newer revision than the one the queue holds a
/// probe answer for, and the queue has to ask for the current revision instead
/// of waiting forever on the superseded one.
#[gpui::test]
fn an_authoritative_overview_read_wakes_a_waiting_auto_send(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, _| {
            let session_id = session(0).id.clone();
            // A verdict pinned to a revision the list has already moved past.
            workbench.auto_continue_turn_statuses.insert(
                session_id.to_string(),
                AutoContinueTurnStatus {
                    session_updated_at_ms: session(0).updated_at_ms,
                    ended_normally: Some(false),
                    confirmed_no_turn: false,
                    explicitly_cancelled: false,
                    blocked_by_terminal_error: false,
                },
            );
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
            let mut settled = session(0);
            settled.state = AgentSessionState::Idle;
            settled.updated_at_ms = session(0).updated_at_ms + 100;
            workbench.sessions = vec![settled];
            workbench.wake_composer_queue_after_overview();
            assert!(
                workbench
                    .cached_auto_continue_turn_status(&session_id, session(0).updated_at_ms + 100)
                    .is_none(),
                "the superseded verdict may not speak for the revision the list shows"
            );
            assert!(
                workbench
                    .composer_queue_ready_after_continuation_session_ids
                    .contains(session_id.as_str()),
                "the waiting auto-send is re-evaluated against the current revision"
            );
        });
    });
}

/// A turn that settles through its own snapshot hands the queued message over.
///
/// This drives the real event path the reader's session takes: a dispatch arms
/// the turn, the authority admits it, and then it settles normally. The queued
/// auto-send behind it must leave on that settle without any further gesture —
/// the failure the reader reported was exactly this message staying put.
#[gpui::test]
fn a_locally_dispatched_turn_settles_the_queued_auto_send(cx: &mut TestAppContext) {
    let (workbench, cx, receiver) = fixture(cx, 1);
    let session_id = session(0).id.clone();
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            let mut running = session(0);
            running.state = AgentSessionState::Running;
            running.updated_at_ms = 50;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(running.clone()), cx);
            workbench.set_session_turn_pending(&session_id, true);
            // A message the reader lined up while the turn was running.
            workbench.composer_queue = vec![head_queue_message(1, &session_id, None)];
        });
    });

    // The authority settles the turn. The settle arms the queue, and the flush
    // the render pass runs is what hands the head over — no second gesture.
    let mut settled = session(0);
    settled.state = AgentSessionState::Idle;
    settled.updated_at_ms = 70;
    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(settled.clone()), cx);
            assert!(
                workbench
                    .composer_queue_ready_after_continuation_session_ids
                    .contains(session_id.as_str()),
                "the settle arms the waiting auto-send for re-evaluation"
            );
        });
    });
    // The queued head waits for the revision's verdict, so it leaves on the
    // flush the render pass runs once the probe has answered — no second
    // gesture. A headless test never paints, so the flush is driven here.
    let mut dispatched = false;
    for _ in 0..400 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            workbench.update(cx, |workbench, cx| {
                workbench.flush_composer_queue_dispatches_after_continuation(window, cx);
            });
        });
        if workbench.read_with(cx, |workbench, _| workbench.composer_queue.is_empty()) {
            dispatched = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        dispatched,
        "the settle hands the queued auto-send on without a second gesture"
    );
    let sent = pump_until(cx, |_| {
        receiver
            .try_recv()
            .is_ok_and(|observed| matches!(observed, Observed::Message(_)))
    });
    assert!(sent, "the submission path received the queued message");
}

#[gpui::test]
fn the_group_row_opens_its_context_menu(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        // The group's members leave the project's compact session list, so the
        // project needs one ungrouped row to stay on screen.
        workbench.sessions.push(session(2));
        group(workbench, 2);
        workbench.selected_session_id = Some(session(0).id);
        workbench.invalidate_sidebar_projection_cache();
        cx.notify();
    });
    draw(cx);
    let row = cx
        .debug_bounds("sidebar-group-row-team")
        .expect("the group row should be painted");
    let position = row.center();
    cx.simulate_mouse_down(position, MouseButton::Right, Default::default());
    cx.simulate_mouse_up(position, MouseButton::Right, Default::default());
    draw(cx);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .sidebar_context_menu_target
            .clone()),
        Some(SidebarContextMenuTarget::Group("team".into())),
        "right-clicking the group row should open its own menu"
    );
    // A menu that opened but never painted would still set the target above.
    // Driving one of its items by keyboard proves a live popup, not just the
    // deferred builder. The title row is not a choice, so one step reaches
    // "Auto continue", which writes the opposite of the effective default the
    // menu read when it was built.
    let project_default = workbench.read_with(cx, |workbench, _| {
        workbench.project_auto_continue_enabled_for("project_team")
    });
    cx.simulate_mouse_move(point(px(0.0), px(0.0)), None, Default::default());
    cx.simulate_keystrokes("down enter");
    draw(cx);
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench
            .ui_state
            .sidebar
            .organization
            .group("team")
            .and_then(|group| group.auto_continue)),
        Some(!project_default),
        "the group menu's Auto continue item should run"
    );
}

/// A native terminal session in a group renders its terminal page.
///
/// The pane used to run every member through the conversation builder, so a
/// terminal tab painted the empty "start a conversation" surface. The whole
/// column is rendered here, not just the source, so the fix is pinned at the
/// boundary the reader sees.
#[gpui::test]
fn a_group_pane_draws_a_terminal_session_as_a_terminal(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        let terminal = terminal_session(0);
        workbench.sessions = vec![terminal.clone(), session(2)];
        workbench.selected_session_id = Some(terminal.id);
        group(workbench, 2);
        workbench.invalidate_sidebar_projection_cache();
        cx.notify();
    });

    let column_workbench = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|cx| TeamColumnHost {
            _subscription: cx.observe(&column_workbench, |_, _, cx| cx.notify()),
            workbench: column_workbench,
        });
        Root::new(host, window, cx)
    });
    draw(cx);
    assert!(
        cx.debug_bounds("session-group-workspace").is_some(),
        "the group workspace should own the column"
    );
    assert!(
        cx.debug_bounds("session-terminal-page").is_some(),
        "the group pane should paint the terminal page"
    );
}

/// Picking a collaborator puts the caret where its chip is, which is the whole
/// entry point to tuning it.
///
/// There is no separate control for this any more: the row is the choice, and
/// the caret landing on the chip is what turns the composer's own runtime
/// controls into that collaborator's. This pins the mechanism the row relies on,
/// so removing the pencil did not also remove the way in.
#[gpui::test]
async fn picking_a_collaborator_lands_the_caret_on_its_chip(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let agent_id = AgentId::parse("claude").expect("agent id");
    let reference = VibexUseRef::runtime_option("option_claude");
    let mention = VibexUseMention::agent(&agent_id, &reference, Some("@Claude"));

    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let input = workbench.ensure_composer_input(window, cx);
            input.update(cx, |input, cx| {
                input.set_value("@Claude review", window, cx)
            });
            input.update(cx, |input, cx| {
                let token = InlineToken::new(mention.encode(), "@Claude").with_label("@Claude");
                input
                    .replace_range_with_token(0.."@Claude".len(), token, window, cx)
                    .expect("the token replaces its label");
            });
            // What inserting a chip does: leave the caret just past it. The
            // subject rule accepts that one-byte adjacency, so the chip is
            // tunable the moment it appears.
            let end = input.read(cx).tokens()[0].range().end;
            input.update(cx, |input, cx| {
                input.set_selected_range(end..end, cx);
            });

            let subject = workbench
                .composer_delegation_subject(cx)
                .expect("a freshly inserted chip must be the subject");
            assert_eq!(subject.agent_id.as_ref(), Some(&agent_id));
            assert_eq!(subject.reference, reference);
        });
    });
}

/// Stopping a running turn from a remote client pauses only that stopped turn's
/// auto-continue on Desktop, matching Desktop's own Stop button.
#[gpui::test]
fn remote_interrupt_event_pauses_next_auto_continue_without_disabling_session(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();

    assert_eq!(
        map_backend_event(BackendEvent::SessionInterrupted(session_id.clone())),
        Some(DesktopEvent::SessionInterrupted(session_id.clone())),
        "native backend interrupt events must reach Desktop's event loop"
    );

    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.set_auto_continue_enabled(session_id.clone(), true, cx);

            let mut running = session(0);
            running.state = AgentSessionState::Running;
            running.updated_at_ms = 50;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(running), cx);

            // Simulate a remote (mobile) client interrupting the running turn.
            workbench.apply_desktop_event(DesktopEvent::SessionInterrupted(session_id.clone()), cx);
            assert!(
                workbench
                    .auto_continue_paused_turn_session_ids
                    .contains(session_id.as_str()),
                "remote interrupt must hold back auto-continue for the stopped turn"
            );
            assert!(
                !workbench
                    .auto_continue_paused_session_ids
                    .contains(session_id.as_str()),
                "remote interrupt must not create a persisted session pause"
            );
            assert!(
                workbench.auto_continue_enabled(&session_id),
                "remote interrupt must leave the session's auto-continue setting enabled"
            );

            // When the stopped turn settles to Idle without ending normally,
            // Desktop must NOT start an auto-continue countdown.
            let mut settled = session(0);
            settled.state = AgentSessionState::Idle;
            settled.updated_at_ms = 70;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(settled), cx);
            workbench.cache_auto_continue_turn_status(&session_id, 70, Some(false), cx);
            workbench.sync_auto_continue_for_session(&session_id, cx);
            assert!(
                workbench
                    .auto_continue_remaining_seconds(&session_id)
                    .is_none(),
                "stopped turn must not trigger auto-continue after settling"
            );

            // Even if SessionUpdated(Idle) raced ahead and armed a countdown
            // before SessionInterrupted arrived, SessionInterrupted cancels it.
            workbench
                .auto_continue_paused_turn_session_ids
                .remove(session_id.as_str());
            workbench.sync_auto_continue_for_session(&session_id, cx);
            assert!(
                workbench
                    .auto_continue_remaining_seconds(&session_id)
                    .is_some(),
                "without the turn-scoped pause, an abnormally settled turn arms the countdown"
            );
            let dirty = workbench
                .apply_desktop_event(DesktopEvent::SessionInterrupted(session_id.clone()), cx);
            assert!(
                dirty,
                "cancelling an active countdown must mark the shell dirty"
            );
            assert!(
                workbench
                    .auto_continue_remaining_seconds(&session_id)
                    .is_none(),
                "a late SessionInterrupted must cancel the raced countdown"
            );

            // Once a new turn starts (Idle -> Running), the turn-scoped pause
            // clears so subsequent turns auto-continue normally again.
            let mut next_running = session(0);
            next_running.state = AgentSessionState::Running;
            next_running.updated_at_ms = 90;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(next_running), cx);
            assert!(
                !workbench
                    .auto_continue_paused_turn_session_ids
                    .contains(session_id.as_str()),
                "starting a new turn must release the previous stop's turn-scoped pause"
            );
        });
    });
}

#[gpui::test]
fn delayed_or_stale_running_snapshot_does_not_clear_stop_pause(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();

    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.set_auto_continue_enabled(session_id.clone(), true, cx);

            // Race 1: user sends a message (turn pending while snapshot is still Idle),
            // clicks Stop before the first Running snapshot arrives, and then the
            // delayed Running snapshot arrives for that same turn.
            let mut idle = session(0);
            idle.state = AgentSessionState::Idle;
            idle.updated_at_ms = 100;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(idle), cx);
            workbench.set_session_turn_pending(&session_id, true);
            workbench.pause_next_auto_continue(&session_id, cx);

            let mut delayed_running = session(0);
            delayed_running.state = AgentSessionState::Running;
            delayed_running.updated_at_ms = 110;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(delayed_running), cx);
            assert!(
                workbench
                    .auto_continue_paused_turn_session_ids
                    .contains(session_id.as_str()),
                "a delayed Running snapshot while the stopped send is still pending must not clear the turn-scoped pause"
            );

            // Race 2: interrupt already settled the session to Idle at t=200, then an
            // out-of-order older Running snapshot at t=150 arrives.
            workbench.set_session_turn_pending(&session_id, false);
            let mut settled = session(0);
            settled.state = AgentSessionState::Idle;
            settled.updated_at_ms = 200;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(settled), cx);
            workbench.pause_next_auto_continue(&session_id, cx);

            let mut stale_running = session(0);
            stale_running.state = AgentSessionState::Running;
            stale_running.updated_at_ms = 150;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(stale_running), cx);
            assert!(
                workbench
                    .auto_continue_paused_turn_session_ids
                    .contains(session_id.as_str()),
                "a stale out-of-order Running snapshot must not clear the stop's turn-scoped pause"
            );
        });
    });
}

#[gpui::test]
fn disabling_auto_continue_clears_countdown_and_probe_state(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();

    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.set_auto_continue_enabled(session_id.clone(), true, cx);

            let mut settled = session(0);
            settled.state = AgentSessionState::Idle;
            settled.updated_at_ms = 70;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(settled), cx);
            workbench.cache_auto_continue_turn_status(&session_id, 70, Some(false), cx);
            workbench.sync_auto_continue_for_session(&session_id, cx);
            assert!(
                workbench
                    .auto_continue_remaining_seconds(&session_id)
                    .is_some(),
                "an incomplete settled turn with auto-continue enabled must arm the countdown"
            );

            workbench.set_auto_continue_enabled(session_id.clone(), false, cx);
            assert!(
                !workbench.auto_continue_enabled(&session_id),
                "disabling auto-continue must remove the session from the enabled set"
            );
            assert!(
                workbench
                    .auto_continue_remaining_seconds(&session_id)
                    .is_none(),
                "disabling auto-continue must immediately cancel any active countdown"
            );
            assert!(
                !workbench
                    .auto_continue_probe_tasks
                    .contains_key(session_id.as_str()),
                "disabling auto-continue must clear in-flight probe tasks"
            );
            assert!(
                !workbench
                    .auto_continue_probe_attempts
                    .contains_key(session_id.as_str()),
                "disabling auto-continue must clear probe retry backoff state"
            );
        });
    });
}

/// A stop survives a relaunch.
///
/// Stop holds back only the continuation of the turn in front of the reader, so
/// it is not the persisted session pause: there is no badge and the preference
/// stays on. The decision is still the reader's, and forgetting it on relaunch
/// re-judged the stopped turn as unfinished and continued it seconds later —
/// which is exactly what a stop is asked to prevent.
#[gpui::test]
fn a_stopped_turn_stays_stopped_across_a_relaunch(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();

    let persisted = cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.set_auto_continue_enabled(session_id.clone(), true, cx);
            workbench.pause_next_auto_continue(&session_id, cx);
            assert!(
                workbench
                    .auto_continue_stopped_session_ids
                    .contains(session_id.as_str()),
                "a stop must be recorded in the set the relaunch restores from"
            );
            assert!(
                !workbench
                    .auto_continue_paused_session_ids
                    .contains(session_id.as_str()),
                "a stop is not the persisted pause: no badge, no resume entry"
            );
            assert!(
                workbench.auto_continue_enabled(&session_id),
                "a stop leaves the session's preference on"
            );
            workbench.ui_state.clone()
        })
    });
    assert!(
        persisted
            .session
            .auto_continue_stopped_session_ids
            .contains(session_id.as_str()),
        "the stop has to reach the file a relaunch reads"
    );

    // The relaunch: a fresh workbench built from the state that was left on
    // disk, meeting the same unfinished turn the reader had stopped.
    let (restarted, cx, _) = fixture(cx, 1);
    cx.update(|window, cx| {
        restarted.update(cx, |workbench, cx| {
            workbench.apply_loaded_ui_state(persisted.clone(), cx);
            let mut settled = session(0);
            settled.state = AgentSessionState::Idle;
            settled.updated_at_ms = 70;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(settled), cx);
            workbench.cache_auto_continue_turn_status(&session_id, 70, Some(false), cx);
            workbench.sync_auto_continue_for_session(&session_id, cx);
            assert!(
                workbench.auto_continue_enabled(&session_id),
                "the preference is restored, so the session still reads as armed"
            );
            assert!(
                workbench
                    .auto_continue_remaining_seconds(&session_id)
                    .is_none(),
                "a relaunch must not continue the turn the reader stopped"
            );
            assert!(
                !workbench
                    .auto_continue_paused_session_ids
                    .contains(session_id.as_str()),
                "the relaunch restores a stop, not a session pause"
            );
            assert!(
                !workbench.auto_continue_paused_turn_session_ids.is_empty(),
                "the restored stop holds the turn back through the turn pause"
            );

            // A turn the reader starts afterwards is a different turn, and the
            // stop no longer speaks for it.
            let mut next_running = session(0);
            next_running.state = AgentSessionState::Running;
            next_running.updated_at_ms = 90;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(next_running), cx);
            assert!(
                !workbench
                    .auto_continue_paused_turn_session_ids
                    .contains(session_id.as_str()),
                "a new turn lifts the stop"
            );
            assert!(
                !workbench
                    .auto_continue_stopped_session_ids
                    .contains(session_id.as_str()),
                "a new turn also lifts the durably recorded stop"
            );
            assert!(
                !workbench
                    .ui_state
                    .session
                    .auto_continue_stopped_session_ids
                    .contains(session_id.as_str()),
                "the lift reaches the file too, or the next launch restores a stop whose turn is over"
            );
            let _ = window;
        });
    });
}

#[gpui::test]
fn auto_continue_skips_explicitly_cancelled_turns_while_preserving_manual_continue(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    let session_id = session(0).id.clone();

    cx.update(|_window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.set_auto_continue_enabled(session_id.clone(), true, cx);

            let mut cancelled_idle = session(0);
            cancelled_idle.state = AgentSessionState::Idle;
            cancelled_idle.updated_at_ms = 70;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(cancelled_idle), cx);

            // Simulate an external interrupt whose timeline ended with
            // `ACP turn stopped: cancelled` without any local UI Stop click.
            workbench.cache_auto_continue_turn_status_with_cancellation(
                &session_id,
                70,
                Some(false),
                true,
                cx,
            );
            workbench.sync_auto_continue_for_session(&session_id, cx);

            assert_eq!(
                workbench.auto_continue_remaining_seconds(&session_id),
                None,
                "explicitly cancelled turns must never start an auto-continue countdown"
            );
            let cached = workbench
                .cached_auto_continue_turn_status(&session_id, 70)
                .expect("turn status should be cached");
            assert!(
                agent_session_turn_requires_continuation(
                    AgentSessionState::Idle,
                    cached.ended_normally
                ),
                "manual Continue must remain available for an explicitly cancelled turn"
            );

            // A subsequent turn that stops abnormally (not explicitly cancelled)
            // still starts auto-continue normally.
            let mut abnormal_idle = session(0);
            abnormal_idle.state = AgentSessionState::Idle;
            abnormal_idle.updated_at_ms = 90;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(abnormal_idle), cx);
            workbench.cache_auto_continue_turn_status_with_cancellation(
                &session_id,
                90,
                Some(false),
                false,
                cx,
            );
            workbench.sync_auto_continue_for_session(&session_id, cx);
            assert_eq!(
                workbench.auto_continue_remaining_seconds(&session_id),
                Some(AUTO_CONTINUE_COUNTDOWN_SECONDS),
                "abnormal stops on later turns should still auto-continue"
            );
        });
    });
}

#[gpui::test]
fn auto_continue_does_not_inherit_project_default_or_run_for_delegated_child_sessions(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 2);
    let root = session(0);
    let child = session(1);

    cx.update(|_window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.delegated_tree.insert(
                child.id.to_string(),
                vibex_core::SessionTreeNode {
                    session_ref: vibex_core::VibexUseRef::session(&child.id),
                    parent_session_ref: Some(vibex_core::VibexUseRef::session(&root.id)),
                    title: child.title.clone(),
                    agent_id: None,
                    agent_label: None,
                    task_ref: None,
                    task_title: None,
                    task_phase: Some(vibex_core::DelegationTaskPhase::Active),
                    completion_policy: None,
                    child_count: 0,
                    has_more_children: false,
                    blocked_on: None,
                    active_descendants: 0,
                    blocked_descendants: 0,
                    current_task_ref: None,
                    updated_at_ms: child.updated_at_ms,
                },
            );

            workbench.set_project_auto_continue_enabled(root.project_id.clone(), true, cx);
            assert!(
                workbench.auto_continue_enabled(&root.id),
                "root sessions should inherit project auto-continue defaults"
            );
            assert!(
                !workbench.auto_continue_enabled(&child.id),
                "delegated child sessions must not inherit project auto-continue defaults"
            );

            // Snapshot updates for a delegated child must not re-enable it via project default.
            let mut child_idle = child.clone();
            child_idle.state = AgentSessionState::Idle;
            child_idle.updated_at_ms = 80;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(child_idle.clone()), cx);
            assert!(!workbench.auto_continue_enabled(&child.id));

            // Even if the child id were present in auto_continue_session_ids without an
            // explicit per-session override, the delegation guard blocks auto-continue.
            workbench
                .auto_continue_session_ids
                .insert(child.id.as_str().to_string());
            workbench.cache_auto_continue_turn_status(&child.id, 80, Some(false), cx);
            workbench.sync_auto_continue_for_session(&child.id, cx);
            assert_eq!(
                workbench.auto_continue_remaining_seconds(&child.id),
                None,
                "delegated child sessions without explicit override must not auto-continue"
            );

            // Even with an explicit per-session override, a cancelled delegated task
            // must never auto-continue.
            workbench.set_auto_continue_enabled(child.id.clone(), true, cx);
            if let Some(node) = workbench.delegated_tree.get_mut(child.id.as_str()) {
                node.task_phase = Some(vibex_core::DelegationTaskPhase::Cancelled);
            }
            workbench.sync_auto_continue_for_session(&child.id, cx);
            assert_eq!(
                workbench.auto_continue_remaining_seconds(&child.id),
                None,
                "cancelled delegated child sessions must never auto-continue"
            );
        });
    });
}

#[gpui::test]
fn remote_pending_message_submission_projects_optimistically_and_hides_initializing_label(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    let existing_session_id = session(0).id.clone();

    let remote_session_id = VibexSessionId::new();
    let remote_agent_id = AgentId::parse("codex").unwrap();
    let fallback_title = agent_session_fallback_title(&remote_agent_id);
    let mut remote_session = session(0);
    remote_session.id = remote_session_id.clone();
    remote_session.agent_id = remote_agent_id;
    remote_session.title = fallback_title.clone();
    remote_session.state = AgentSessionState::Initializing;

    let pending = PendingMessageSubmission {
        submission_id: MessageSubmissionId::new(),
        session_id: remote_session_id.clone(),
        message_idempotency_key: "mobile-turn-1".to_string(),
        after_sequence: 1,
        submitted_at_ms: 1_000,
        text: "Investigate mobile startup flash".to_string(),
        attachments: Vec::new(),
        mentions: Vec::new(),
        provenance: vibex_core::MessageProvenance::HumanInput,
    };

    assert_eq!(
        map_backend_event(BackendEvent::MessageSubmission(
            MessageSubmissionLiveEvent::Queued(pending.clone())
        )),
        Some(DesktopEvent::MessageSubmission(
            MessageSubmissionLiveEvent::Queued(pending.clone())
        ))
    );
    assert_eq!(
        sidebar_session_state_label(
            AgentSessionState::Initializing,
            crate::locale::strings(crate::locale::ResolvedLocale::En),
        ),
        None,
        "initializing sessions should render the running spinner without an Initializing text badge"
    );

    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            // Remote session arrives in Initializing with fallback title, then
            // its pre-dispatch durable submission arrives via live event.
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(remote_session.clone()), cx);
            assert!(workbench.apply_desktop_event(
                DesktopEvent::MessageSubmission(MessageSubmissionLiveEvent::Queued(
                    pending.clone()
                )),
                cx
            ));

            let projected = workbench
                .registered_session(remote_session_id.as_str())
                .expect("remote session should be registered");
            assert_eq!(projected.title, "Investigate mobile startup flash");
            assert!(workbench.session_turn_pending(&remote_session_id));
            assert!(
                workbench
                    .optimistic_user_message_for_submission(&remote_session_id, "mobile-turn-1")
                    .is_some()
            );

            // Selecting the remote session while initializing must display the
            // optimistic user message immediately without a loading skeleton.
            workbench.select_session_with_history(remote_session_id.clone(), false, cx);
            assert!(!workbench.agent_loading);
            assert_eq!(workbench.pending_optimistic_user_messages().len(), 1);
            assert_eq!(
                workbench.pending_optimistic_user_messages()[0].text,
                "Investigate mobile startup flash"
            );

            // A locally installed optimistic row with the same key must never be
            // overwritten or cleared by remote MessageSubmission live events.
            workbench.install_optimistic_user_message(OptimisticUserMessage {
                session_id: existing_session_id.clone(),
                message_idempotency_key: Some("local-turn-1".to_string()),
                item_id: TimelineItemId::new(),
                after_sequence: 0,
                submitted_at_ms: 500,
                text: "Local draft".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                provenance: vibex_core::MessageProvenance::HumanInput,
            });
            let local_duplicate = PendingMessageSubmission {
                submission_id: MessageSubmissionId::new(),
                session_id: existing_session_id.clone(),
                message_idempotency_key: "local-turn-1".to_string(),
                after_sequence: 0,
                submitted_at_ms: 500,
                text: "Remote copy".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                provenance: vibex_core::MessageProvenance::HumanInput,
            };
            assert!(!workbench.apply_desktop_event(
                DesktopEvent::MessageSubmission(MessageSubmissionLiveEvent::Queued(
                    local_duplicate.clone()
                )),
                cx
            ));
            assert!(!workbench.apply_desktop_event(
                DesktopEvent::MessageSubmission(MessageSubmissionLiveEvent::Settled {
                    submission_id: local_duplicate.submission_id,
                    session_id: existing_session_id.clone(),
                    message_idempotency_key: "local-turn-1".to_string(),
                    status: MessageSubmissionStatus::Failed,
                }),
                cx
            ));
            assert_eq!(
                workbench
                    .optimistic_user_message_for_submission(&existing_session_id, "local-turn-1")
                    .map(|row| row.text.as_str()),
                Some("Local draft")
            );

            // Settling the remote submission with Failed clears its optimistic
            // row and releases the running turn-pending indicator.
            assert!(workbench.apply_desktop_event(
                DesktopEvent::MessageSubmission(MessageSubmissionLiveEvent::Settled {
                    submission_id: pending.submission_id,
                    session_id: remote_session_id.clone(),
                    message_idempotency_key: "mobile-turn-1".to_string(),
                    status: MessageSubmissionStatus::Failed,
                }),
                cx
            ));
            assert!(
                workbench
                    .optimistic_user_message_for_submission(&remote_session_id, "mobile-turn-1")
                    .is_none()
            );
            assert!(!workbench.session_turn_pending(&remote_session_id));
        });
    });
}

#[gpui::test]
fn delegated_followup_preserves_bot_proxy_style_and_queued_turns_stay_out_of_active_timeline(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _) = fixture(cx, 1);
    let parent_session_id = session(0).id.clone();
    let child_session_id = VibexSessionId::new();
    let bot_id = vibex_core::BotId::new();

    let mut child_session = session(0);
    child_session.id = child_session_id.clone();
    child_session.title = "Child delegated session".to_string();
    child_session.state = AgentSessionState::Running;

    let delegated_provenance =
        |op_tag: &str, actor_bot_id: Option<vibex_core::BotId>, actor_bot_name: Option<&str>| {
            vibex_core::MessageProvenance::DelegatedInput {
                actor_session_ref: vibex_core::VibexUseRef::session(&parent_session_id),
                task_ref: None,
                operation_ref: vibex_core::VibexUseRef::operation(
                    &vibex_core::VibexOperationId::parse(op_tag).unwrap(),
                ),
                actor_bot_id,
                actor_bot_name: actor_bot_name.map(str::to_string),
            }
        };

    // Pure attribution contract: bot_id or non-empty bot_name triggers delegated bot proxy style;
    // non-Bot subagent delegation (both None) keeps plain user bubble.
    let full_bot_prov =
        delegated_provenance("operation_attr_1", Some(bot_id.clone()), Some("方方"));
    assert_eq!(
        bot_wiring::bot_delegated_input_attribution(Some(&full_bot_prov)),
        Some((Some(&bot_id), Some("方方")))
    );
    let name_only_bot_prov = delegated_provenance("operation_attr_2", None, Some("方方"));
    assert_eq!(
        bot_wiring::bot_delegated_input_attribution(Some(&name_only_bot_prov)),
        Some((None, Some("方方")))
    );
    let non_bot_subagent_prov = delegated_provenance("operation_attr_3", None, None);
    assert_eq!(
        bot_wiring::bot_delegated_input_attribution(Some(&non_bot_subagent_prov)),
        None
    );

    let turn1_provenance =
        delegated_provenance("operation_turn_1", Some(bot_id.clone()), Some("方方"));
    let turn2_provenance =
        delegated_provenance("operation_turn_2", Some(bot_id.clone()), Some("方方"));

    let turn1_user_item = TimelineItem {
        id: TimelineItemId::new(),
        session_id: child_session_id.clone(),
        sequence: 1,
        timestamp_ms: 1_000,
        source: TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
            text: "Initial delegated task".to_string(),
            provenance: turn1_provenance.clone(),
            ..Default::default()
        }),
    };
    let turn1_reply_item = TimelineItem {
        id: TimelineItemId::new(),
        session_id: child_session_id.clone(),
        sequence: 2,
        timestamp_ms: 2_000,
        source: TimelineSource::Agent,
        kind: vibex_core::TimelineItemKind::AgentMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload: TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
            text: "Done with turn 1".to_string(),
            is_final: true,
        }),
    };

    cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(child_session.clone()), cx);
            workbench.selected_session_id = Some(child_session_id.clone());
            workbench.view_session_id = Some(child_session_id.clone());
            workbench
                .timeline
                .replace_authoritative(child_session_id.clone(), vec![turn1_user_item.clone()]);
            workbench.rebuild_timeline_sizes();

            // Bug 2: While Turn 1 is still Running, a queued Turn 2 pending submission
            // must NOT be installed into optimistic_user_messages or projected at the bottom
            // of the timeline with an empty Preparing / running timer block.
            let queued_turn2 = PendingMessageSubmission {
                submission_id: MessageSubmissionId::new(),
                session_id: child_session_id.clone(),
                message_idempotency_key: "vibex-use:op_turn_2".to_string(),
                after_sequence: 1,
                submitted_at_ms: 1_500,
                text: "Follow-up delegated prompt".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                provenance: turn2_provenance.clone(),
            };
            assert!(
                !workbench.apply_desktop_event(
                    DesktopEvent::MessageSubmission(MessageSubmissionLiveEvent::Queued(
                        queued_turn2.clone()
                    )),
                    cx
                ),
                "queued follow-up turn must be rejected while Turn 1 is still Running"
            );
            assert!(
                workbench
                    .optimistic_user_message_for_submission(
                        &child_session_id,
                        "vibex-use:op_turn_2"
                    )
                    .is_none()
            );
            let turns_during_turn1 = workbench.conversation_turns_cached();
            assert_eq!(turns_during_turn1.len(), 1);
            assert!(
                !turns_during_turn1[0].superseded,
                "active Turn 1 must stay live and not be superseded by a queued Turn 2"
            );

            // Once Turn 1 finishes (assistant reply + Idle), promoted Turn 2 enters the active
            // timeline and preserves its DelegatedInput provenance on the optimistic row.
            workbench.timeline.replace_authoritative(
                child_session_id.clone(),
                vec![turn1_user_item.clone(), turn1_reply_item.clone()],
            );
            let mut idle_child = child_session.clone();
            idle_child.state = AgentSessionState::Idle;
            workbench.apply_desktop_event(DesktopEvent::SessionUpdated(idle_child.clone()), cx);
            let promoted_turn2 = PendingMessageSubmission {
                after_sequence: 2,
                submitted_at_ms: 2_500,
                ..queued_turn2
            };
            assert!(
                workbench.apply_desktop_event(
                    DesktopEvent::MessageSubmission(MessageSubmissionLiveEvent::Queued(
                        promoted_turn2
                    )),
                    cx
                ),
                "promoted Turn 2 must install optimistically once Turn 1 is idle"
            );
            workbench.rebuild_timeline_sizes();

            let turns_after_promotion = workbench.conversation_turns_cached();
            assert_eq!(turns_after_promotion.len(), 2);
            assert!(turns_after_promotion[0].complete);
            let turn2_row = turns_after_promotion[1]
                .user_row
                .as_ref()
                .expect("promoted Turn 2 must render its user row");
            assert_eq!(turn2_row.body, "Follow-up delegated prompt");

            // Bug 1 (optimistic follow-up in main pane): resolve_user_message_row_metadata
            // must recover DelegatedInput provenance from the optimistic row instead of None.
            let (_, _, _, resolved_turn2_provenance) =
                workbench.resolve_user_message_row_metadata(turn2_row);
            assert_eq!(
                bot_wiring::bot_delegated_input_attribution(resolved_turn2_provenance.as_ref()),
                Some((Some(&bot_id), Some("方方"))),
                "optimistic vibex_send_message follow-up must resolve bot delegated attribution"
            );

            // Bug 1 (Child Agent Rail): persisted Turn 1 and Turn 2 in child_agent_timelines
            // must also resolve DelegatedInput provenance instead of degrading to beige bubbles.
            let turn2_persisted_item = TimelineItem {
                id: TimelineItemId::new(),
                session_id: child_session_id.clone(),
                sequence: 3,
                timestamp_ms: 2_600,
                source: TimelineSource::User,
                kind: vibex_core::TimelineItemKind::UserMessage,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                    text: "Follow-up delegated prompt".to_string(),
                    provenance: turn2_provenance.clone(),
                    ..Default::default()
                }),
            };
            let mut child_timeline = TimelineModel::default();
            child_timeline.replace_authoritative(
                child_session_id.clone(),
                vec![turn1_user_item, turn1_reply_item, turn2_persisted_item],
            );
            let child_turns =
                child_timeline.conversation_turns(Some(AgentSessionState::Idle), false);
            workbench.child_agent_timelines.insert(
                child_session_id.as_str().to_string(),
                ChildAgentTimelineState {
                    session: Some(idle_child),
                    timeline: child_timeline,
                    loaded: true,
                    loading: false,
                    error: None,
                    load_generation: 1,
                    projection: ChildAgentProjection::default(),
                },
            );
            workbench.child_agent_render_session = Some(child_session_id.clone());
            let child_turn2_row = child_turns[1]
                .user_row
                .as_ref()
                .expect("child timeline Turn 2 user row");
            let (_, _, _, child_resolved_provenance) =
                workbench.resolve_user_message_row_metadata(child_turn2_row);
            assert_eq!(
                bot_wiring::bot_delegated_input_attribution(child_resolved_provenance.as_ref()),
                Some((Some(&bot_id), Some("方方"))),
                "Child Agent Rail must resolve bot delegated attribution for follow-up messages"
            );
            workbench.child_agent_render_session = None;
        });
    });
}

#[gpui::test]
fn remote_enqueue_resolves_runtime_for_unopened_running_session(cx: &mut TestAppContext) {
    let (workbench, cx, _) = fixture(cx, 2);
    let active_session = session(0);
    let mut unopened_running = session(1);
    unopened_running.state = AgentSessionState::Running;
    let expected_selection = selection("gpt-5.4");

    cx.update(|_window, cx| {
        workbench.update(cx, |workbench, _| {
            workbench.sessions = vec![active_session.clone(), unopened_running.clone()];
            workbench.selected_session_id = Some(active_session.id.clone());
            workbench.view_session_id = Some(active_session.id.clone());
            workbench.session_views.clear();
            workbench.optimistic_runtime_selections.clear();
            workbench.runtime_selection_uninitialized_sessions.clear();
            workbench.runtime_catalog = Some(std::sync::Arc::new(SessionRuntimeOptionCatalog {
                revision: 1,
                agents: Vec::new(),
                auth_sources: Vec::new(),
                options: vec![SessionRuntimeOption {
                    selection: expected_selection.clone(),
                    agent_label: "Codex".to_string(),
                    auth_source_label: "Test".to_string(),
                    model_label: "gpt-5.4".to_string(),
                    reasoning_efforts: Vec::new(),
                    modes: Vec::new(),
                    features: Vec::new(),
                    availability: RuntimeOptionAvailability::Available,
                    member_count: 1,
                    auto_routes: false,
                }],
            }));

            // The session has never been opened on desktop, so the view-only
            // lookup has no entry for it.
            assert!(
                workbench
                    .runtime_selection_for_session(&unopened_running.id)
                    .is_none()
            );

            // Remote queueing must still resolve the runtime selection and
            // accept the message into the authoritative composer queue.
            assert!(workbench.enqueue_queued_send(
                &unopened_running.id,
                "Follow up from mobile",
                &[],
                &[],
                None,
            ));
            assert_eq!(workbench.composer_queue.len(), 1);
            assert_eq!(workbench.composer_queue[0].session_id, unopened_running.id);
            assert_eq!(workbench.composer_queue[0].text, "Follow up from mobile");
            assert_eq!(
                workbench.composer_queue[0].desired_runtime,
                expected_selection
            );
            let published = workbench.published_queued_sends();
            assert_eq!(published.len(), 1);
            assert_eq!(published[0].text, "Follow up from mobile");
        });
    });
}

#[gpui::test]
fn route_group_recommendations_dismissal_persists_across_relaunch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir should exist");
    let ui_state_path = dir.path().join("desktop-ui-state.json");

    let (workbench, cx, _) = fixture(cx, 1);
    let management_view = cx.update(|_, cx| {
        workbench.update(cx, |workbench, cx| {
            // Use a long throttle window and seed an initial write so a subsequent
            // throttled `queue_ui_state()` call would stay buffered without flushing.
            workbench.ui_writer = Some(ThrottledUiStateWriter::new(
                UiStateStore::new(&ui_state_path),
                60_000,
            ));
            workbench.queue_ui_state();
            assert!(
                !workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_dismissed()
            );
            assert!(
                workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_open()
            );
            workbench.management_view.clone()
        })
    });
    cx.update(|_, cx| {
        management_view.update(cx, |management, cx| {
            management.dismiss_route_group_recommendations_for_test(cx);
        });
    });

    // The dismissal must be flushed to disk immediately without waiting for
    // another UI mutation or window close.
    assert!(
        ui_state_path.exists(),
        "dismissing recommendations must write desktop-ui-state.json"
    );
    let persisted = UiStateStore::new(&ui_state_path)
        .load_read_only()
        .expect("persisted ui state should load")
        .state;
    assert!(
        persisted.route_group_recommendations_dismissed,
        "dismissing recommendations must immediately persist to desktop-ui-state.json"
    );

    // On relaunch, the workbench boots with default UI state (dismissed = false)
    // and then hydrates asynchronously via `apply_loaded_ui_state`.
    let (restarted, cx, _) = fixture(cx, 1);
    cx.update(|_, cx| {
        restarted.update(cx, |workbench, cx| {
            assert!(
                !workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_dismissed(),
                "fresh boot starts with default state before async hydration"
            );
            workbench.apply_loaded_ui_state(persisted.clone(), cx);
            assert!(workbench.ui_state.route_group_recommendations_dismissed);
            assert!(
                workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_dismissed(),
                "async UI state hydration must sync dismissed flag into ManagementCenter"
            );
            assert!(
                !workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_open(),
                "relaunch must keep recommendations collapsed once dismissed"
            );
        });
    });

    // If the user dismisses recommendations before async UI state finishes loading
    // a stale `false` from disk, hydration must preserve `true` and flush it.
    let early_path = dir.path().join("desktop-ui-state-early.json");
    let (early_workbench, cx, _) = fixture(cx, 1);
    let early_management_view = cx.update(|_, cx| early_workbench.read(cx).management_view.clone());
    cx.update(|_, cx| {
        early_management_view.update(cx, |management, cx| {
            management.dismiss_route_group_recommendations_for_test(cx);
        });
    });
    cx.update(|_, cx| {
        early_workbench.update(cx, |workbench, cx| {
            assert!(workbench.ui_state.route_group_recommendations_dismissed);

            workbench.ui_writer = Some(ThrottledUiStateWriter::new(
                UiStateStore::new(&early_path),
                60_000,
            ));
            let stale_loaded = DesktopUiStateV1::default();
            assert!(!stale_loaded.route_group_recommendations_dismissed);
            workbench.apply_loaded_ui_state(stale_loaded, cx);

            assert!(workbench.ui_state.route_group_recommendations_dismissed);
            assert!(
                workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_dismissed()
            );
            assert!(
                !workbench
                    .management_view
                    .read(cx)
                    .route_group_recommendations_open()
            );
        });
    });
    assert!(
        early_path.exists(),
        "an early dismissal before async hydration must write desktop-ui-state.json"
    );
    let early_persisted = UiStateStore::new(&early_path)
        .load_read_only()
        .expect("early ui state should load")
        .state;
    assert!(
        early_persisted.route_group_recommendations_dismissed,
        "an early dismissal before async hydration must be flushed once ui_writer attaches"
    );
}

/// A split that is not a group runs the same pane gestures on its own layout,
/// and none of them reach the group the sessions are not in: no group is
/// created or changed, and the sidebar organization stays exactly as it was.
/// Merging it returns the plain session view.
#[gpui::test]
fn an_ad_hoc_pane_host_splits_and_merges_without_touching_any_group(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let ids: Vec<String> = (0..3).map(|index| session(index).id.to_string()).collect();
        let organization = workbench.ui_state.sidebar.organization.clone();
        workbench.ad_hoc_pane_layout = Some(PaneLayout::single_pane(
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            &ids,
        ));
        let host = PaneHostKey::AdHoc;
        assert_eq!(workbench.pane_host_session_ids(&host), ids);

        workbench.drop_session_group_tab(
            &host,
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            &ids[2],
            SessionGroupPaneDropRegion::Right,
            cx,
        );
        let layout = workbench.pane_layout(&host).unwrap();
        assert_eq!(layout.tree.pane_count(), 2);
        let new_pane = layout.tree.pane_containing_session(&ids[2]).unwrap();
        assert_ne!(new_pane, vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID);
        assert_eq!(
            workbench.session_group_session_pane(&host, &ids[2]),
            Some(new_pane.clone())
        );

        workbench.focus_session_group_tab(&host, &new_pane, &ids[2], cx);
        assert_eq!(
            workbench.pane_layout(&host).unwrap().focused_pane_id,
            new_pane
        );

        // Merging an ad-hoc split leaves nothing to split: it dissolves back
        // to the plain session view.
        workbench.merge_session_group_panes(&host, cx);
        assert!(workbench.pane_layout(&host).is_none());
        assert!(workbench.ad_hoc_pane_layout.is_none());

        assert_eq!(workbench.ui_state.sidebar.organization, organization);
        assert!(
            workbench
                .pane_layout(&PaneHostKey::Group("team".into()))
                .is_none()
        );
    });
}

/// A group host keeps driving the group's own layout through the same calls.
#[gpui::test]
fn a_group_pane_host_edits_the_groups_layout(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        group(workbench, 3);
        let host = PaneHostKey::Group("team".into());
        assert_eq!(workbench.active_pane_host(), Some(host.clone()));
        let moved = session(1).id.to_string();
        workbench.drop_session_group_tab(
            &host,
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            &moved,
            SessionGroupPaneDropRegion::Bottom,
            cx,
        );
        let group = workbench
            .ui_state
            .sidebar
            .organization
            .group("team")
            .unwrap();
        assert_eq!(group.pane_layout.tree.pane_count(), 2);
        assert_eq!(
            workbench.pane_layout(&host).map(|layout| &layout.tree),
            Some(&group.pane_layout.tree)
        );
        assert!(workbench.ad_hoc_pane_layout.is_none());
    });
}

/// Puts `index` among the sidebar's root sessions, where a row the user can
/// Alt-click is painted. The fixture starts every other session as delegated.
fn promote_to_root(workbench: &mut VibexWorkbench, index: usize) {
    workbench
        .delegated_sessions
        .remove(session(index).id.as_str());
    workbench.sessions.push(session(index));
    workbench.invalidate_sidebar_projection_cache();
}

fn ad_hoc_pane_count(workbench: &VibexWorkbench) -> usize {
    workbench
        .ad_hoc_pane_layout
        .as_ref()
        .map_or(0, |layout| layout.tree.pane_count())
}

fn ad_hoc_direction(workbench: &VibexWorkbench) -> Option<vibex_desktop_model::SplitDirection> {
    match &workbench.ad_hoc_pane_layout.as_ref()?.tree {
        PaneTree::Split { direction, .. } => Some(*direction),
        PaneTree::Pane { .. } => None,
    }
}

/// Alt-click on a sidebar row opens that session beside the one being read,
/// in a split that belongs to no group and is never written to the sidebar.
#[gpui::test]
fn alt_clicking_a_sidebar_row_opens_it_in_an_ad_hoc_split(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    let organization = workbench.update(cx, |workbench, cx| {
        promote_to_root(workbench, 1);
        cx.notify();
        workbench.ui_state.sidebar.organization.clone()
    });
    draw(cx);
    let row = cx
        .debug_bounds("sidebar-session-select-session_team_1")
        .expect("the second root session row is rendered");
    cx.simulate_click(row.center(), Modifiers::alt());
    draw(cx);
    workbench.update(cx, |workbench, _| {
        assert_eq!(ad_hoc_pane_count(workbench), 2);
        assert_eq!(
            ad_hoc_direction(workbench),
            Some(vibex_desktop_model::SplitDirection::Horizontal)
        );
        let layout = workbench.ad_hoc_pane_layout.as_ref().unwrap();
        assert_eq!(
            layout.painted_session_ids(),
            [session(0).id.to_string(), session(1).id.to_string()]
        );
        assert_eq!(workbench.selected_session_id, Some(session(1).id));
        assert_eq!(
            layout.focused_session_id().as_deref(),
            Some(session(1).id.as_str())
        );
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        // Local only: nothing reached the sidebar organization.
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
    });
}

/// A session dropped on the plain session view lands where a group pane would
/// put it: the right half splits right, the bottom band splits down, and the
/// top of the view adds it as a tab.
#[gpui::test]
fn a_drop_on_the_single_session_view_splits_by_region(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    let bounds = gpui::Bounds::new(
        gpui::point(gpui::px(0.0), gpui::px(0.0)),
        gpui::size(gpui::px(1000.0), gpui::px(800.0)),
    );
    let dragged = session(1).id.to_string();
    let cases = [
        (
            gpui::point(gpui::px(800.0), gpui::px(300.0)),
            SessionGroupPaneDropRegion::Right,
            Some(vibex_desktop_model::SplitDirection::Horizontal),
            2,
        ),
        (
            gpui::point(gpui::px(300.0), gpui::px(700.0)),
            SessionGroupPaneDropRegion::Bottom,
            Some(vibex_desktop_model::SplitDirection::Vertical),
            2,
        ),
        (
            gpui::point(gpui::px(300.0), gpui::px(80.0)),
            SessionGroupPaneDropRegion::TabGroup,
            None,
            1,
        ),
    ];
    for (position, region, direction, panes) in cases {
        workbench.update(cx, |workbench, cx| {
            workbench.dissolve_ad_hoc_pane_layout();
            workbench.select_session(session(0).id, cx);
            assert_eq!(workbench.active_pane_host(), None);
            workbench.track_single_session_drop(&dragged, bounds, position, cx);
            assert_eq!(
                workbench
                    .session_group_pane_drop_target
                    .as_ref()
                    .map(|target| (target.pane_id.as_str(), target.region)),
                Some((SINGLE_SESSION_DROP_PANE_ID, region))
            );
            workbench.drop_on_single_session_view(&dragged, cx);
            assert_eq!(ad_hoc_pane_count(workbench), panes, "{region:?}");
            assert_eq!(ad_hoc_direction(workbench), direction, "{region:?}");
            assert_eq!(
                workbench
                    .ad_hoc_pane_layout
                    .as_ref()
                    .unwrap()
                    .tree
                    .ordered_session_ids(),
                [session(0).id.to_string(), dragged.clone()],
                "{region:?}"
            );
            assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
            assert!(workbench.session_group_pane_drop_target.is_none());
        });
    }
    // The session already on screen has nothing to split beside.
    workbench.update(cx, |workbench, cx| {
        workbench.dissolve_ad_hoc_pane_layout();
        workbench.select_session(session(0).id, cx);
        workbench.track_single_session_drop(
            session(0).id.as_str(),
            bounds,
            gpui::point(gpui::px(800.0), gpui::px(300.0)),
            cx,
        );
        assert!(workbench.session_group_pane_drop_target.is_none());
        workbench.drop_on_single_session_view(session(0).id.as_str(), cx);
        assert!(workbench.ad_hoc_pane_layout.is_none());
    });
}

/// Selecting a session the split does not hold leaves split view without
/// discarding the split; selecting one of its sessions brings it back, with
/// that session's pane holding the keyboard.
#[gpui::test]
fn leaving_an_ad_hoc_split_keeps_it_for_the_way_back(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        let layout = workbench.ad_hoc_pane_layout.clone();

        workbench.select_session(session(2).id, cx);
        assert_eq!(workbench.active_pane_host(), None);
        assert_eq!(workbench.ad_hoc_pane_layout, layout);

        workbench.select_session(session(0).id, cx);
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        let layout = workbench.ad_hoc_pane_layout.as_ref().unwrap();
        assert_eq!(
            layout.focused_session_id().as_deref(),
            Some(session(0).id.as_str()),
            "the selected session's pane takes the keyboard back"
        );
    });
}

/// An ad-hoc split wins over a group for a session it holds, because the
/// split is only ever opened on purpose; the group comes back for members the
/// split does not hold, unchanged.
#[gpui::test]
fn an_explicit_ad_hoc_split_wins_over_the_group_it_borrows_from(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 4);
    workbench.update(cx, |workbench, cx| {
        group(workbench, 3);
        let organization = workbench.ui_state.sidebar.organization.clone();
        let host = PaneHostKey::Group("team".into());
        assert_eq!(workbench.active_pane_host(), Some(host.clone()));

        assert!(workbench.open_in_split(
            session(3).id.as_str(),
            vibex_desktop_model::SplitDirection::Vertical,
            cx,
        ));
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        workbench.select_session(session(0).id, cx);
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
        workbench.select_session(session(1).id, cx);
        assert_eq!(workbench.active_pane_host(), Some(host));
        // Selecting a member focuses its tab in the group, as it always did.
        let organization = workbench.ui_state.sidebar.organization.clone();

        // A sidebar drop on a group pane still joins the group; the same drop
        // on an ad-hoc pane only places the session.
        workbench.drop_sidebar_session_on_group_pane(
            &PaneHostKey::AdHoc,
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            session(1).id.as_str(),
            &[],
            SessionGroupPaneDropRegion::TabGroup,
            cx,
        );
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
        assert!(
            workbench
                .ad_hoc_pane_layout
                .as_ref()
                .unwrap()
                .tree
                .pane_containing_session(session(1).id.as_str())
                .is_some()
        );
    });
}

fn tab_drag(host: PaneHostKey, index: usize) -> SessionGroupTabDrag {
    SessionGroupTabDrag {
        host,
        session_id: session(index).id.to_string(),
        label: SharedString::from(format!("session {index}")),
        agent_id: String::new(),
    }
}

/// A pane takes a tab drag only from its own host. A drag that outlived the
/// host it started in — the active host switched mid-drag — is refused and
/// leaves both layouts as they were; without the guard an edge drop would open
/// an empty pane in the host in front, since every host's first pane is
/// `main`. A drag from the host in front still splits.
#[gpui::test]
fn a_tab_dragged_from_another_host_is_refused_by_the_panes_in_front(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 4);
    workbench.update(cx, |workbench, cx| {
        group(workbench, 3);
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let group_host = PaneHostKey::Group("team".into());
        workbench.ad_hoc_pane_layout = Some(PaneLayout::single_pane(
            main,
            &[session(3).id.to_string(), session(0).id.to_string()],
        ));
        let organization = workbench.ui_state.sidebar.organization.clone();
        let ad_hoc = workbench.ad_hoc_pane_layout.clone();
        let edge = |workbench: &mut VibexWorkbench| {
            workbench.session_group_pane_drop_target = Some(SessionGroupPaneDropTarget {
                pane_id: main.to_string(),
                region: SessionGroupPaneDropRegion::Right,
            });
        };

        // A group tab over the ad-hoc split, and an ad-hoc tab over the group.
        edge(workbench);
        workbench.drop_session_group_tab_drag_on_pane(
            &tab_drag(group_host.clone(), 1),
            &PaneHostKey::AdHoc,
            main,
            cx,
        );
        assert_eq!(workbench.ad_hoc_pane_layout, ad_hoc);
        assert!(workbench.session_group_pane_drop_target.is_none());
        edge(workbench);
        workbench.drop_session_group_tab_drag_on_pane(
            &tab_drag(PaneHostKey::AdHoc, 3),
            &group_host,
            main,
            cx,
        );
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
        assert!(workbench.session_group_pane_drop_target.is_none());
        let mut stale = tab_drag(group_host.clone(), 1);
        workbench.session_group_tab_removal_active = true;
        assert!(workbench.refuse_cross_host_tab_drop(&stale, &PaneHostKey::AdHoc, cx));
        assert!(!workbench.session_group_tab_removal_active);
        stale.host = PaneHostKey::AdHoc;
        assert!(!workbench.refuse_cross_host_tab_drop(&stale, &PaneHostKey::AdHoc, cx));

        // The same gesture from the host in front lands.
        edge(workbench);
        workbench.drop_session_group_tab_drag_on_pane(
            &tab_drag(PaneHostKey::AdHoc, 0),
            &PaneHostKey::AdHoc,
            main,
            cx,
        );
        assert_eq!(ad_hoc_pane_count(workbench), 2);
        assert_ne!(
            workbench
                .ad_hoc_pane_layout
                .as_ref()
                .unwrap()
                .tree
                .pane_containing_session(session(0).id.as_str())
                .as_deref(),
            Some(main)
        );
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
    });
}

/// Both of a pane's tab-drop handlers go through the host guard; the plain
/// session view and the sidebar, which have no pane host to compare with, do
/// not.
#[test]
fn only_pane_tab_drops_compare_the_drags_host() {
    let source = crate::app::app_source();
    let section = |start: &str, end: &str| {
        source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{start} should remain inspectable"))
    };
    let pane = section(
        "    fn render_session_group_pane(",
        "\n    fn render_session_group_pane_content(",
    );
    assert!(pane.contains("this.refuse_cross_host_tab_drop(drag, &drop_host, cx)"));
    assert!(pane.contains("this.drop_session_group_tab_drag_on_pane(drag, &host, &pane_id, cx)"));
    let on_pane = section(
        "    fn drop_session_group_tab_drag_on_pane(",
        "\n    fn drop_session_group_tab(",
    );
    assert!(on_pane.contains("self.refuse_cross_host_tab_drop(drag, host, cx)"));
    let surface = section(
        "    fn render_single_session_drop_surface(",
        "\n    fn track_single_session_drop(",
    );
    assert!(!surface.contains("refuse_cross_host_tab_drop("));
    let sidebar = section(
        "    fn render_agent_sidebar(",
        "\n    fn render_sidebar_root_children(",
    );
    assert!(!sidebar.contains("refuse_cross_host_tab_drop("));
    assert!(sidebar.contains("match drag.host.group_id()"));
}

/// The ad-hoc layout is saved in `DesktopUiStateV1::session_split` under the
/// runtime authority on screen, and nowhere else: a change queues a ui-state
/// write and leaves the sidebar organization — what remote clients sync —
/// exactly as it was. Merging the split forgets the saved copy.
#[gpui::test]
fn an_ad_hoc_layout_change_is_saved_under_its_authority(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir should exist");
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        workbench.ui_writer = Some(ThrottledUiStateWriter::new(
            UiStateStore::new(dir.path().join("desktop-ui-state.json")),
            60_000,
        ));
        let pending = |workbench: &VibexWorkbench| {
            workbench
                .ui_writer
                .as_ref()
                .is_some_and(ThrottledUiStateWriter::has_pending_write)
        };
        let authority = SidebarUiState::LOCAL_AUTHORITY;
        let organization = workbench.ui_state.sidebar.organization.clone();
        let revision = workbench.sidebar_organization_view().revision;
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let ids: Vec<String> = (0..3).map(|index| session(index).id.to_string()).collect();
        workbench.ad_hoc_pane_layout = Some(PaneLayout::single_pane(main, &ids));
        assert!(!pending(workbench));

        workbench.drop_session_group_tab(
            &PaneHostKey::AdHoc,
            main,
            &ids[2],
            SessionGroupPaneDropRegion::Right,
            cx,
        );
        assert_eq!(ad_hoc_pane_count(workbench), 2);
        assert!(pending(workbench), "the ad-hoc split is saved");
        assert_eq!(
            workbench.ui_state.session_split.get(authority),
            workbench.ad_hoc_pane_layout.as_ref()
        );
        assert_eq!(workbench.ui_state.session_split.len(), 1);
        // Local only: the sidebar organization and its revision are untouched.
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
        assert_eq!(workbench.sidebar_organization_view().revision, revision);

        workbench.merge_session_group_panes(&PaneHostKey::AdHoc, cx);
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert!(
            workbench.ui_state.session_split.is_empty(),
            "a merged split is forgotten"
        );
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
    });
}

/// A split saved by an earlier run comes back once the authority's sessions
/// have loaded. Panes whose sessions no longer exist are dropped, and a split
/// left with nothing to split is forgotten rather than restored.
#[gpui::test]
fn a_saved_ad_hoc_split_is_restored_without_its_missing_sessions(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    workbench.update(cx, |workbench, _| {
        let authority = SidebarUiState::LOCAL_AUTHORITY.to_string();
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let mut saved = PaneLayout::single_pane(
            main,
            &[session(0).id.to_string(), session(1).id.to_string()],
        );
        let second = saved
            .split_with_new_session(
                main,
                session(1).id.as_str(),
                vibex_desktop_model::SplitDirection::Horizontal,
                "pane-2",
                "split-1",
            )
            .unwrap();
        saved
            .split_with_new_session(
                &second,
                "session_team_gone",
                vibex_desktop_model::SplitDirection::Vertical,
                "pane-3",
                "split-2",
            )
            .unwrap();
        assert_eq!(saved.tree.pane_count(), 3);
        workbench
            .ui_state
            .session_split
            .insert(authority.clone(), saved);

        // Nothing is restored before the session list is known.
        workbench.sessions_loaded = false;
        workbench.restore_ad_hoc_pane_layout();
        assert!(workbench.ad_hoc_pane_layout.is_none());

        workbench.sessions_loaded = true;
        workbench.reconcile_sidebar_state();
        let restored = workbench
            .ad_hoc_pane_layout
            .clone()
            .expect("the saved split is restored");
        assert_eq!(restored.tree.pane_ids(), [main, "pane-2"]);
        assert_eq!(
            restored.tree.ordered_session_ids(),
            [session(0).id.to_string(), session(1).id.to_string()]
        );
        assert_eq!(
            workbench.ui_state.session_split.get(&authority),
            Some(&restored),
            "the saved copy no longer names the missing session"
        );
        // The selected session is in the split, so the split is in front with
        // its pane holding the keyboard.
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        assert_eq!(
            restored.focused_session_id().as_deref(),
            Some(session(0).id.as_str())
        );

        // A saved split that would come back as the plain view is forgotten.
        workbench.park_ad_hoc_pane_layout();
        workbench.ui_state.session_split.insert(
            authority.clone(),
            PaneLayout::single_pane(
                main,
                &[session(0).id.to_string(), "session_team_gone".to_string()],
            ),
        );
        workbench.reconcile_sidebar_state();
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert!(workbench.ui_state.session_split.is_empty());
    });
}

/// Switching runtime authority parks the split instead of forgetting it: the
/// saved copy stays under the authority it belongs to.
#[gpui::test]
fn an_authority_switch_parks_the_ad_hoc_split(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        let saved = workbench.ad_hoc_pane_layout.clone();
        assert!(saved.is_some());
        workbench.reset_authority_state(cx);
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert!(workbench.new_session_pane_target.is_none());
        assert_eq!(
            workbench
                .ui_state
                .session_split
                .get(SidebarUiState::LOCAL_AUTHORITY),
            saved.as_ref()
        );
    });
}

/// Registers `index` as a session of another project and Worktree.
fn register_foreign_session(workbench: &mut VibexWorkbench, index: usize) -> AgentSession {
    let mut foreign = session(index);
    foreign.project_id = ProjectId::parse("project_other").unwrap();
    foreign.workspace_id = WorkspaceId::parse("workspace_other").unwrap();
    foreign.workspace_root = "/other-test".into();
    workbench
        .delegated_sessions
        .insert(foreign.id.to_string(), foreign.clone());
    foreign
}

/// An ad-hoc split holds sessions of different projects and Worktrees side by
/// side. In group scope the right-hand column of a session the split shows is
/// keyed by its own Worktree — even when the session is also a group member —
/// because preview tabs and file paths only mean something in one checkout.
#[gpui::test]
fn an_ad_hoc_split_keeps_each_worktrees_column_apart_in_group_scope(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        workbench.ui_state.workbench.workspace_state_scope = WorkspaceStateScope::Group;
        group(workbench, 2);
        let foreign = register_foreign_session(workbench, 2);
        assert_eq!(
            workbench.workspace_state_owner(&session(0)),
            "group:team",
            "a group member keeps its group's column outside a split"
        );

        assert!(workbench.open_in_split(
            foreign.id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert_eq!(ad_hoc_pane_count(workbench), 2);
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        assert_eq!(workbench.workspace_state_owner(&foreign), "workspace_other");
        assert_eq!(
            workbench.workspace_state_owner(&session(0)),
            "workspace_team",
            "the split, not the group, shows this member"
        );
        // A member the split does not hold still shares its group's column.
        assert_eq!(workbench.workspace_state_owner(&session(1)), "group:team");
    });
}

/// "New chat here" in an empty ad-hoc pane starts a draft in the Worktree of
/// the session beside it, and the session the draft creates lands in that
/// pane and takes the keyboard.
#[gpui::test]
fn new_chat_here_fills_the_empty_ad_hoc_pane_it_was_started_from(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
    let empty_pane = workbench.update(cx, |workbench, cx| {
        let foreign = register_foreign_session(workbench, 1);
        workbench.workspaces.push((
            ProjectRecord {
                id: foreign.project_id.clone(),
                name: "Other project".into(),
                root_path: "/other-test".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            WorkspaceRecord {
                id: foreign.workspace_id.clone(),
                project_id: foreign.project_id.clone(),
                root_path: "/other-test".into(),
                mode: WorkspaceMode::CurrentCheckout,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
        ));
        assert!(workbench.open_in_split(
            foreign.id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        let foreign_pane = workbench
            .ad_hoc_pane_layout
            .as_ref()
            .and_then(|layout| layout.tree.pane_containing_session(foreign.id.as_str()))
            .unwrap();
        let layout = workbench.ad_hoc_pane_layout.as_mut().unwrap();
        let empty_pane = layout
            .tree
            .split_open_pane(
                &foreign_pane,
                vibex_desktop_model::SplitDirection::Vertical,
                "pane-empty",
                "split-empty",
                SessionGroupSplitPosition::After,
            )
            .unwrap();
        workbench.commit_pane_layout_change(&PaneHostKey::AdHoc);
        empty_pane
    });
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.open_new_session_in_pane(&PaneHostKey::AdHoc, &empty_pane, window, cx);
        })
    });
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.new_session_open);
        assert_eq!(
            workbench.new_session_pane_target,
            Some((PaneHostKey::AdHoc, empty_pane.clone()))
        );
        assert_eq!(
            workbench
                .new_session_workspace
                .project_id
                .as_ref()
                .map(ProjectId::as_str),
            Some("project_other"),
            "the draft targets the pane's neighbour, not the selected session"
        );

        let mut created = session(5);
        created.project_id = ProjectId::parse("project_other").unwrap();
        created.workspace_id = WorkspaceId::parse("workspace_other").unwrap();
        workbench.open_pending_new_session(
            created.clone(),
            selection("worker-model"),
            None,
            false,
            watch::channel(false).0,
            cx,
        );
        assert!(workbench.new_session_pane_target.is_none());
        let layout = workbench.ad_hoc_pane_layout.as_ref().unwrap();
        assert_eq!(
            layout.tree.pane_containing_session(created.id.as_str()),
            Some(empty_pane.clone())
        );
        assert_eq!(layout.focused_pane_id, empty_pane);
        assert_eq!(workbench.selected_session_id, Some(created.id));
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        assert!(layout.tree.contains_pane(main));
    });
}

/// "New chat here" in a group's empty pane starts the draft in the group,
/// and the session it creates joins the group in that pane.
#[gpui::test]
fn new_chat_here_fills_the_empty_group_pane_it_was_started_from(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
    let empty_pane = workbench.update(cx, |workbench, _| {
        group(workbench, 2);
        let group = workbench
            .ui_state
            .sidebar
            .organization
            .group_mut("team")
            .unwrap();
        group
            .pane_layout
            .tree
            .split_open_pane(
                main,
                vibex_desktop_model::SplitDirection::Horizontal,
                "pane-empty",
                "split-empty",
                SessionGroupSplitPosition::After,
            )
            .unwrap()
    });
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            let host = PaneHostKey::Group("team".into());
            workbench.open_new_session_in_pane(&host, &empty_pane, window, cx);
        })
    });
    workbench.update(cx, |workbench, cx| {
        assert_eq!(workbench.new_session_group_id.as_deref(), Some("team"));
        let created = session(5);
        workbench.open_pending_new_session(
            created.clone(),
            selection("worker-model"),
            None,
            false,
            watch::channel(false).0,
            cx,
        );
        let group = workbench
            .ui_state
            .sidebar
            .organization
            .group("team")
            .unwrap();
        assert!(group.contains(created.id.as_str()));
        assert_eq!(
            group
                .pane_layout
                .tree
                .pane_containing_session(created.id.as_str()),
            Some(empty_pane.clone())
        );
        assert!(workbench.ad_hoc_pane_layout.is_none());
    });
}

/// "Save as group" turns a single-Worktree split into a session group that
/// keeps the split's arrangement; the split and its saved copy go, and the
/// group is what shows those sessions from then on.
#[gpui::test]
fn saving_an_ad_hoc_split_as_a_group_keeps_its_arrangement(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    let split = workbench.update(cx, |workbench, cx| {
        assert!(workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert!(workbench.open_in_split(
            session(2).id.as_str(),
            vibex_desktop_model::SplitDirection::Vertical,
            cx,
        ));
        assert!(matches!(
            workbench.save_split_as_group_availability(),
            SaveSplitAsGroupAvailability::Available { .. }
        ));
        workbench.ad_hoc_pane_layout.clone().unwrap()
    });
    let saved = cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.save_ad_hoc_split_as_group(window, cx)
        })
    });
    assert!(saved);
    workbench.update(cx, |workbench, _| {
        let organization = &workbench.ui_state.sidebar.organization;
        let group_id = organization
            .group_of_session(session(0).id.as_str())
            .expect("the split's sessions form a group")
            .to_string();
        let group = organization.group(&group_id).unwrap();
        assert_eq!(group.workspace_id, "workspace_team");
        assert_eq!(group.member_count(), 3);
        assert_eq!(group.pane_layout.tree, split.tree);
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert!(workbench.ui_state.session_split.is_empty());
        assert_eq!(
            workbench.active_pane_host(),
            Some(PaneHostKey::Group(group_id))
        );
    });
}

/// "Save as group" stays disabled, with its reason, for a split that spans
/// Worktrees or holds a session another group already has.
#[gpui::test]
fn save_as_group_is_refused_for_mixed_worktrees_and_grouped_sessions(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 4);
    workbench.update(cx, |workbench, cx| {
        let foreign = register_foreign_session(workbench, 3);
        assert!(workbench.open_in_split(
            foreign.id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        let availability = workbench.save_split_as_group_availability();
        assert_eq!(availability, SaveSplitAsGroupAvailability::MixedWorktrees);
        assert!(availability.disabled_reason().is_some());

        workbench.dissolve_ad_hoc_pane_layout();
        workbench.select_session(session(0).id, cx);
        group(workbench, 2);
        assert!(workbench.open_in_split(
            session(2).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert_eq!(
            workbench.save_split_as_group_availability(),
            SaveSplitAsGroupAvailability::AlreadyGrouped
        );
    });
    let organization = workbench.update(cx, |workbench, _| {
        workbench.ui_state.sidebar.organization.clone()
    });
    let saved = cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.save_ad_hoc_split_as_group(window, cx)
        })
    });
    assert!(!saved);
    workbench.update(cx, |workbench, _| {
        assert_eq!(workbench.ui_state.sidebar.organization, organization);
        assert!(workbench.ad_hoc_pane_layout.is_some());
    });
}

/// Ctrl+Alt+W closes the focused pane; a split closed down to one pane
/// returns the plain session view.
#[gpui::test]
fn ctrl_alt_w_closes_the_focused_ad_hoc_pane(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    // The shortcut table binds the chord to the action the workbench handles.
    assert!(FOUNDATION_SHORTCUTS.contains(&("close_session_pane", CLOSE_SESSION_PANE_SHORTCUT)));
    #[cfg(not(target_os = "macos"))]
    assert_eq!(CLOSE_SESSION_PANE_SHORTCUT, "ctrl-alt-w");
    cx.update(|_, cx| {
        let mut bindings = Vec::new();
        bind_action(&mut bindings, "ctrl-alt-w", "close_session_pane", false, cx);
        assert_eq!(bindings.len(), 1);
        assert!(bindings[0].action().partial_eq(&CloseSessionPane));
        let keystroke = &bindings[0].keystrokes()[0];
        assert!(keystroke.modifiers().control && keystroke.modifiers().alt);
        assert_eq!(keystroke.key(), "w");
    });
    let close_pane = |workbench: &Entity<VibexWorkbench>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            workbench.update(cx, |workbench, cx| {
                workbench.on_close_session_pane(&CloseSessionPane, window, cx)
            })
        });
    };
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert!(workbench.open_in_split(
            session(2).id.as_str(),
            vibex_desktop_model::SplitDirection::Vertical,
            cx,
        ));
        assert_eq!(ad_hoc_pane_count(workbench), 3);
        assert_eq!(workbench.selected_session_id, Some(session(2).id));
    });
    close_pane(&workbench, cx);
    workbench.update(cx, |workbench, _| {
        assert_eq!(ad_hoc_pane_count(workbench), 2);
        let layout = workbench.ad_hoc_pane_layout.as_ref().unwrap();
        assert!(
            layout
                .tree
                .pane_containing_session(session(2).id.as_str())
                .is_none(),
            "the focused pane's session left the split"
        );
        let selected = workbench.selected_session_id.clone().unwrap();
        assert_eq!(
            layout.focused_session_id().as_deref(),
            Some(selected.as_str()),
            "the keyboard moved to a pane the split still has"
        );
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
    });
    close_pane(&workbench, cx);
    workbench.update(cx, |workbench, _| {
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert_eq!(workbench.active_pane_host(), None);
        assert!(workbench.selected_session_id.is_some());
    });
    // Without a split in front the chord is not the workbench's to take.
    workbench.update(cx, |workbench, cx| {
        assert!(!workbench.close_focused_ad_hoc_pane(cx));
    });
}

/// An ad-hoc split is bounded by the same pane limit as a group's: a split
/// past it is refused and leaves the layout and the selection untouched.
#[gpui::test]
fn an_ad_hoc_split_stops_at_the_pane_limit(cx: &mut TestAppContext) {
    let limit = vibex_desktop_model::SESSION_GROUP_PANE_LIMIT;
    let (workbench, cx, _receiver) = fixture(cx, limit + 1);
    workbench.update(cx, |workbench, cx| {
        for index in 1..limit {
            assert!(workbench.open_in_split(
                session(index).id.as_str(),
                vibex_desktop_model::SplitDirection::Horizontal,
                cx,
            ));
        }
        assert_eq!(ad_hoc_pane_count(workbench), limit);
        let layout = workbench.ad_hoc_pane_layout.clone();
        let selected = workbench.selected_session_id.clone();
        assert!(!workbench.open_in_split(
            session(limit).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        workbench.place_session_in_ad_hoc_pane(
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            session(limit).id.as_str(),
            SessionGroupPaneDropRegion::Right,
            cx,
        );
        assert_eq!(workbench.ad_hoc_pane_layout, layout);
        assert_eq!(workbench.selected_session_id, selected);
    });
}

/// Ctrl+Alt+W only acts on a split the reader is looking at. Behind Bot mode,
/// Settings, another tab or the new-session flow the split is left alone, the
/// selection stays where it is, and the chord is not taken.
#[gpui::test]
fn ctrl_alt_w_leaves_a_split_hidden_behind_another_page_alone(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert!(workbench.open_in_split(
            session(2).id.as_str(),
            vibex_desktop_model::SplitDirection::Vertical,
            cx,
        ));
        assert!(workbench.ad_hoc_split_on_screen());
    });
    type Cover = fn(&mut VibexWorkbench, bool);
    let covers: [(&str, Cover); 5] = [
        ("Bot mode", |workbench, on| {
            workbench.bot_shell.bot_mode = on
        }),
        ("Settings", |workbench, on| workbench.settings_open = on),
        ("New Session", |workbench, on| {
            workbench.new_session_open = on
        }),
        ("Usage", |workbench, on| {
            workbench.ui_state.workbench.active_tab = if on { "usage" } else { "agent" }.into();
        }),
        ("Management", |workbench, on| {
            workbench.ui_state.workbench.active_tab =
                if on { "management" } else { "agent" }.into();
        }),
    ];
    for (page, cover) in covers {
        let (layout, selected, tab) = workbench.update(cx, |workbench, _| {
            cover(workbench, true);
            assert_eq!(
                workbench.active_pane_host(),
                Some(PaneHostKey::AdHoc),
                "{page}: the split is still behind the page"
            );
            assert!(!workbench.ad_hoc_split_on_screen(), "{page}");
            (
                workbench.ad_hoc_pane_layout.clone(),
                workbench.selected_session_id.clone(),
                workbench.ui_state.workbench.active_tab.clone(),
            )
        });
        cx.update(|window, cx| {
            workbench.update(cx, |workbench, cx| {
                workbench.on_close_session_pane(&CloseSessionPane, window, cx)
            })
        });
        workbench.update(cx, |workbench, cx| {
            assert!(!workbench.close_focused_ad_hoc_pane(cx), "{page}");
            assert_eq!(workbench.ad_hoc_pane_layout, layout, "{page}");
            assert_eq!(workbench.selected_session_id, selected, "{page}");
            assert_eq!(workbench.ui_state.workbench.active_tab, tab, "{page}");
            cover(workbench, false);
        });
    }
    // Back on the split, the chord closes its focused pane again.
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.ad_hoc_split_on_screen());
        assert!(workbench.close_focused_ad_hoc_pane(cx));
        assert_eq!(ad_hoc_pane_count(workbench), 2);
    });
}

/// Closing a pane settles the split like every other change: a lone pane that
/// still holds two tabs stays a split, and closing that last pane leaves it.
#[gpui::test]
fn closing_down_to_one_pane_keeps_a_split_that_still_has_tabs(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let ids: Vec<String> = (0..3).map(|index| session(index).id.to_string()).collect();
        workbench.ad_hoc_pane_layout = Some(PaneLayout::single_pane(main, &ids));
        workbench.drop_session_group_tab(
            &PaneHostKey::AdHoc,
            main,
            &ids[2],
            SessionGroupPaneDropRegion::Right,
            cx,
        );
        assert_eq!(ad_hoc_pane_count(workbench), 2);
        workbench.select_session(session(2).id, cx);
        assert!(workbench.ad_hoc_split_on_screen());

        // The focused pane held `2`; the other still holds `0` and `1`.
        assert!(workbench.close_focused_ad_hoc_pane(cx));
        let layout = workbench
            .ad_hoc_pane_layout
            .as_ref()
            .expect("one pane with two tabs is still a split");
        assert_eq!(layout.tree.pane_count(), 1);
        assert_eq!(layout.tree.ordered_session_ids(), ids[..2]);
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
        let selected = workbench.selected_session_id.clone().unwrap();
        assert!(ids[..2].contains(&selected.to_string()));

        // Closing the only pane is leaving the split.
        assert!(workbench.close_focused_ad_hoc_pane(cx));
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert_eq!(workbench.selected_session_id, Some(selected));
    });
}

/// A split whose every session is gone dissolves even when it kept empty
/// panes the reader opened: nothing could select it again.
#[gpui::test]
fn an_ad_hoc_split_left_with_only_empty_panes_dissolves(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    let split_with_empty_panes = |session_id: &str| {
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let mut layout = PaneLayout::single_pane(main, &[session_id.to_string()]);
        for (from, pane, split) in [(main, "pane-2", "split-1"), ("pane-2", "pane-3", "split-2")] {
            layout
                .tree
                .split_open_pane(
                    from,
                    vibex_desktop_model::SplitDirection::Horizontal,
                    pane,
                    split,
                    vibex_desktop_model::SessionGroupSplitPosition::After,
                )
                .expect("an empty pane should open");
        }
        layout
    };
    workbench.update(cx, |workbench, cx| {
        // Its last session taken out through the tab menu.
        workbench.ad_hoc_pane_layout = Some(split_with_empty_panes(session(1).id.as_str()));
        workbench.remove_session_from_ad_hoc_split(session(1).id.as_str(), cx);
        assert!(workbench.ad_hoc_pane_layout.is_none());

        // Its last session deleted.
        workbench.ad_hoc_pane_layout = Some(split_with_empty_panes(session(2).id.as_str()));
        workbench
            .deleted_session_ids
            .insert(session(2).id.to_string());
        workbench.prune_ad_hoc_pane_layout();
        assert!(workbench.ad_hoc_pane_layout.is_none());
    });
}

/// At the pane limit "Open in split" is unavailable, and an Alt-click on a row
/// is refused in place: the reader stays on the split instead of the click
/// falling through to an ordinary selection of the row.
#[gpui::test]
fn alt_click_at_the_pane_limit_stays_on_the_split(cx: &mut TestAppContext) {
    let limit = vibex_desktop_model::SESSION_GROUP_PANE_LIMIT;
    let (workbench, cx, _receiver) = fixture(cx, limit + 1);
    let (layout, selected) = workbench.update(cx, |workbench, cx| {
        promote_to_root(workbench, limit);
        for index in 1..limit {
            assert!(workbench.open_in_split(
                session(index).id.as_str(),
                vibex_desktop_model::SplitDirection::Horizontal,
                cx,
            ));
        }
        assert_eq!(ad_hoc_pane_count(workbench), limit);
        assert_eq!(
            workbench.open_in_split_availability(session(limit).id.as_str()),
            OpenInSplitAvailability::PaneLimitReached
        );
        cx.notify();
        (
            workbench.ad_hoc_pane_layout.clone(),
            workbench.selected_session_id.clone(),
        )
    });
    draw(cx);
    let row = cx
        .debug_bounds(format!("sidebar-session-select-session_team_{limit}").leak())
        .expect("the extra root session row is rendered");
    cx.simulate_click(row.center(), Modifiers::alt());
    draw(cx);
    workbench.update(cx, |workbench, _| {
        assert_eq!(workbench.ad_hoc_pane_layout, layout);
        assert_eq!(workbench.selected_session_id, selected);
        assert_eq!(workbench.active_pane_host(), Some(PaneHostKey::AdHoc));
    });
    // Below the limit the same row can open beside the selection again.
    workbench.update(cx, |workbench, cx| {
        assert!(workbench.close_focused_ad_hoc_pane(cx));
        assert_eq!(
            workbench.open_in_split_availability(session(limit).id.as_str()),
            OpenInSplitAvailability::Available
        );
        // Nothing to split beside: the selected session itself.
        let selected = workbench.selected_session_id.clone().unwrap();
        assert_eq!(
            workbench.open_in_split_availability(selected.as_str()),
            OpenInSplitAvailability::NothingToSplitBeside
        );
    });
}

/// A session on its way out — removed, deleted or archived, but not yet gone
/// from the window's lists — cannot be opened in or placed in the split.
#[gpui::test]
fn a_hidden_session_does_not_enter_the_ad_hoc_split(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        workbench
            .optimistically_removed_session_ids
            .insert(session(1).id.to_string());
        assert_eq!(
            workbench.open_in_split_availability(session(1).id.as_str()),
            OpenInSplitAvailability::NothingToSplitBeside
        );
        assert!(!workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert!(workbench.ad_hoc_pane_layout.is_none());

        assert!(workbench.open_in_split(
            session(2).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        let layout = workbench.ad_hoc_pane_layout.clone();
        workbench.place_session_in_ad_hoc_pane(
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            session(1).id.as_str(),
            SessionGroupPaneDropRegion::TabGroup,
            cx,
        );
        assert_eq!(workbench.ad_hoc_pane_layout, layout);
        assert_eq!(workbench.selected_session_id, Some(session(2).id));
    });
}

/// The entry points share one placement path, and the plain view's drag
/// handlers resolve the pointer with the very function a group pane uses.
#[test]
fn single_session_view_drops_resolve_through_the_group_pane_region() {
    let source = crate::app::app_source();
    let section = |start: &str, end: &str| {
        source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{start} should remain inspectable"))
    };
    let column = section(
        "    fn render_column_page(",
        "\n    fn render_single_session_drop_surface(",
    );
    assert_eq!(
        column
            .matches("self.render_single_session_drop_surface(")
            .count(),
        2,
        "both plain session pages — conversation and terminal — take drops"
    );
    let surface = section(
        "    fn render_single_session_drop_surface(",
        "\n    fn track_single_session_drop(",
    );
    assert!(surface.contains("DragMoveEvent<SidebarSessionDrag>"));
    assert!(surface.contains("DragMoveEvent<SessionGroupTabDrag>"));
    assert!(surface.contains("drag: &SidebarSessionDrag"));
    assert!(surface.contains("session_group_drop_overlay(region, cx)"));
    let track = section(
        "    fn track_single_session_drop(",
        "\n    fn drop_on_single_session_view(",
    );
    assert!(track.contains("session_group_pane_drop_region(bounds, position, false)"));
    let drop = section(
        "    fn drop_on_single_session_view(",
        "\n    fn render_shell(",
    );
    assert!(drop.contains("self.open_session_in_ad_hoc_split(session_id, region, cx)"));
    let open_in_split = section(
        "    fn open_in_split(",
        "\n    fn close_focused_ad_hoc_pane(",
    );
    assert!(open_in_split.contains("self.open_session_in_ad_hoc_split(session_id, region, cx)"));
    // A sidebar drop on an ad-hoc pane is placed, never grouped.
    let sidebar_drop = section(
        "    fn drop_sidebar_session_on_group_pane(",
        "\n    fn place_session_in_ad_hoc_pane(",
    );
    let ad_hoc_branch = sidebar_drop
        .split_once("let Some(group_id) = host.group_id() else {")
        .and_then(|(_, tail)| tail.split_once("};"))
        .map(|(body, _)| body)
        .expect("the ad-hoc branch should remain inspectable");
    assert!(ad_hoc_branch.contains("self.place_session_in_ad_hoc_pane("));
    assert!(!ad_hoc_branch.contains("add_sessions_to_group"));
}

/// The ad-hoc split's merge and close-pane controls must sit horizontally
/// beside the focused session's heading on the single title-bar row rather
/// than stacking onto a second line inside `title-bar-main`.
#[gpui::test]
fn ad_hoc_split_title_bar_controls_stay_on_the_heading_row(cx: &mut TestAppContext) {
    struct TeamTitleBarHost {
        workbench: Entity<VibexWorkbench>,
        _subscription: Subscription,
    }

    impl Render for TeamTitleBarHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(
                self.workbench
                    .update(cx, |workbench, cx| workbench.render_title_bar(window, cx)),
            )
        }
    }

    let (workbench, sidebar_cx, _receiver) = fixture(cx, 2);
    workbench.update(sidebar_cx, |workbench, cx| {
        promote_to_root(workbench, 1);
        assert!(workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
    });

    let title_workbench = workbench.clone();
    let (_, title_cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|cx| TeamTitleBarHost {
            _subscription: cx.observe(&title_workbench, |_, _, cx| cx.notify()),
            workbench: title_workbench,
        });
        Root::new(host, window, cx)
    });
    draw(title_cx);
    let heading = title_cx
        .debug_bounds("title-session-heading")
        .expect("focused session heading renders in the title bar");
    let controls = title_cx
        .debug_bounds("title-ad-hoc-split-controls")
        .expect("ad-hoc split controls render in the title bar");
    assert!(
        controls.left() >= heading.right(),
        "ad-hoc split controls ({controls:?}) must sit to the right of the session heading ({heading:?})"
    );
    assert!(
        (controls.center().y - heading.center().y).abs() <= gpui::px(2.0),
        "ad-hoc split controls ({controls:?}) must share the same row as the session heading ({heading:?})"
    );
    assert!(
        controls.bottom() <= gpui::px(TITLE_BAR_HEIGHT),
        "ad-hoc split controls ({controls:?}) must stay within TITLE_BAR_HEIGHT ({TITLE_BAR_HEIGHT})"
    );
}

/// Splitting or moving the selected session's tab keeps `focused_pane_id`
/// aligned with its new pane so `close_focused_ad_hoc_pane` closes the pane the
/// reader is looking at, even if `focused_pane_id` ever drifted from
/// `selected_session_id`.
#[gpui::test]
fn ad_hoc_tab_split_keeps_focused_pane_synced_for_close(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let ids: Vec<String> = (0..3).map(|i| session(i).id.to_string()).collect();
        workbench.selected_session_id = Some(session(0).id);
        let mut layout = PaneLayout::single_pane(main, &[ids[0].clone(), ids[1].clone()]);
        let right_pane = layout
            .split_with_new_session(
                main,
                &ids[2],
                vibex_desktop_model::SplitDirection::Horizontal,
                "pane-right",
                "split-root",
            )
            .expect("second pane should open");
        layout.focus_pane(main);
        workbench.ad_hoc_pane_layout = Some(layout);

        // Splitting the selected tab (`ids[0]`) out of `main` moves focus to
        // its new pane so closing the focused pane closes `ids[0]`, not `ids[1]`.
        workbench.drop_session_group_tab(
            &PaneHostKey::AdHoc,
            main,
            &ids[0],
            SessionGroupPaneDropRegion::Right,
            cx,
        );
        let layout = workbench
            .ad_hoc_pane_layout
            .as_ref()
            .expect("ad-hoc split stays open");
        let split_pane = layout
            .tree
            .pane_containing_session(&ids[0])
            .expect("selected session should live in its new split pane");
        assert_ne!(split_pane, main);
        assert_eq!(layout.focused_pane_id, split_pane);

        assert!(workbench.close_focused_ad_hoc_pane(cx));
        let layout = workbench
            .ad_hoc_pane_layout
            .as_ref()
            .expect("two panes remain after closing the third");
        assert!(layout.tree.pane_containing_session(&ids[0]).is_none());
        assert!(layout.tree.pane_containing_session(&ids[1]).is_some());
        assert!(layout.tree.pane_containing_session(&ids[2]).is_some());

        // Defensive check: even if `focused_pane_id` disagrees with
        // `selected_session_id`, closing the focused pane targets the selected
        // session's pane.
        workbench.selected_session_id = Some(session(2).id);
        workbench
            .ad_hoc_pane_layout
            .as_mut()
            .expect("layout exists")
            .focused_pane_id = main.to_string();
        assert!(workbench.close_focused_ad_hoc_pane(cx));
        // Closing `right_pane` leaves only `main` with one session (`ids[1]`),
        // dissolving the split and moving selection to `ids[1]`.
        assert!(workbench.ad_hoc_pane_layout.is_none());
        assert_eq!(workbench.selected_session_id, Some(session(1).id));
        let _ = right_pane;
    });
}

/// Hovering or dropping a dragged sidebar session over the center pane clears
/// stale sidebar drop highlights and drag state, and the sidebar drop-highlight
/// helpers stay quiet whenever no drag is active.
#[gpui::test]
fn ad_hoc_center_drop_clears_sidebar_drag_targets_and_idle_helpers_return_none(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let seed_sidebar_drag = |workbench: &mut VibexWorkbench| {
            let item = SidebarOrganizationItem::Session(session(0).id.to_string());
            let runtime_id = LOCAL_RUNTIME_ID.to_string();
            workbench.sidebar_organization_drop_target = Some(SidebarOrganizationDropTarget {
                runtime_id: runtime_id.clone(),
                moving: vec![SidebarOrganizationItem::Session(session(1).id.to_string())],
                target: item.clone(),
                position: SidebarOrganizationDropPosition::After,
            });
            workbench.sidebar_organization_root_drop_target = Some((
                runtime_id.clone(),
                vec![item],
                SidebarOrganizationScope::Root,
            ));
            workbench.sidebar_session_drop_target = Some(SidebarSessionDropTarget {
                runtime_id: runtime_id.clone(),
                session_id: session(0).id,
                after: true,
            });
            workbench.sidebar_project_drop_target = Some(SidebarProjectDropTarget {
                runtime_id: runtime_id.clone(),
                project_id: "project-1".to_string(),
                after: false,
            });
            workbench.sidebar_session_drag_state = Some(SidebarSessionDragState {
                runtime_id,
                workspace_id: "ws-1".to_string(),
                project_id: "project-1".to_string(),
                session_id: session(1).id,
                session_ids: vec![session(1).id.to_string()],
                original_ids: vec![session(0).id.to_string(), session(1).id.to_string()],
                preview_ids: vec![session(0).id.to_string(), session(1).id.to_string()],
                flat_preview_enabled: false,
                group_id: None,
            });
        };

        seed_sidebar_drag(workbench);
        let item = SidebarOrganizationItem::Session(session(0).id.to_string());
        assert_eq!(
            workbench.sidebar_organization_drop_position(&item, cx),
            None,
            "idle render must not paint stale sidebar organization drop indicators"
        );
        assert!(
            !workbench.sidebar_organization_root_drop_active(&SidebarOrganizationScope::Root, cx),
            "idle render must not paint stale root drop indicators"
        );

        let bounds = gpui::Bounds {
            origin: gpui::point(gpui::px(0.0), gpui::px(0.0)),
            size: gpui::size(gpui::px(800.0), gpui::px(600.0)),
        };
        let right_edge = gpui::point(gpui::px(750.0), gpui::px(300.0));

        workbench.track_single_session_drop(session(1).id.as_str(), bounds, right_edge, cx);
        assert!(workbench.sidebar_organization_drop_target.is_none());
        assert!(workbench.sidebar_organization_root_drop_target.is_none());
        assert!(workbench.sidebar_session_drop_target.is_none());
        assert!(workbench.sidebar_project_drop_target.is_none());

        seed_sidebar_drag(workbench);
        workbench.drop_on_single_session_view(session(1).id.as_str(), cx);
        assert!(workbench.sidebar_organization_drop_target.is_none());
        assert!(workbench.sidebar_session_drag_state.is_none());
        assert_eq!(ad_hoc_pane_count(workbench), 2);

        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        seed_sidebar_drag(workbench);
        workbench.track_session_group_pane_drop(
            &PaneHostKey::AdHoc,
            main,
            None,
            bounds,
            right_edge,
            cx,
        );
        assert!(workbench.sidebar_organization_drop_target.is_none());
        assert!(workbench.sidebar_organization_root_drop_target.is_none());
        assert!(workbench.sidebar_session_drop_target.is_none());
        assert!(workbench.sidebar_project_drop_target.is_none());

        seed_sidebar_drag(workbench);
        workbench.drop_sidebar_session_on_group_pane(
            &PaneHostKey::AdHoc,
            main,
            session(2).id.as_str(),
            &[session(2).id.to_string()],
            SessionGroupPaneDropRegion::Content,
            cx,
        );
        assert!(workbench.sidebar_organization_drop_target.is_none());
        assert!(workbench.sidebar_session_drag_state.is_none());
    });
}

/// Removing the selected session from an ad-hoc split when focus lands on an
/// empty sibling pane falls back to another painted session instead of leaving
/// the reader stranded on the removed session.
#[gpui::test]
fn ad_hoc_remove_session_falls_back_to_painted_session_when_focused_pane_is_empty(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let ids: Vec<String> = (0..3).map(|i| session(i).id.to_string()).collect();
        let mut layout = PaneLayout::single_pane(main, &[ids[0].clone()]);
        let _right_pane = layout
            .split_with_new_session(
                main,
                &ids[1],
                vibex_desktop_model::SplitDirection::Horizontal,
                "pane-right",
                "split-root",
            )
            .expect("second pane should open");
        let _empty_pane = layout
            .tree
            .split_open_pane(
                main,
                vibex_desktop_model::SplitDirection::Vertical,
                "pane-empty",
                "split-empty",
                SessionGroupSplitPosition::After,
            )
            .expect("empty sibling pane should open");
        assert_eq!(layout.tree.pane_count(), 3);
        layout.focus_pane(main);
        workbench.ad_hoc_pane_layout = Some(layout);
        workbench.selected_session_id = Some(session(0).id);

        workbench.remove_session_from_ad_hoc_split(&ids[0], cx);

        assert_eq!(
            workbench.selected_session_id,
            Some(session(1).id),
            "selection must move to the remaining painted session instead of staying on the removed session"
        );
        assert_eq!(
            ad_hoc_pane_count(workbench),
            2,
            "the empty sibling pane and remaining session pane both stay open"
        );
        assert!(
            workbench.active_pane_host() == Some(PaneHostKey::AdHoc),
            "the reader stays in the ad-hoc split with its remaining session"
        );
    });
}

/// Once a split reaches `SESSION_GROUP_PANE_LIMIT`, sidebar edge drops report
/// `PaneLimitReached` without mutating the layout, content/tab drops still
/// work, the tab menu disables its split actions, and the drop overlay hides
/// split-edge cues.
#[gpui::test]
fn ad_hoc_pane_limit_disables_tab_split_suppresses_overlay_and_reports_sidebar_refusal(
    cx: &mut TestAppContext,
) {
    let limit = vibex_desktop_model::SESSION_GROUP_PANE_LIMIT;
    let (workbench, cx, _receiver) = fixture(cx, limit + 1);
    workbench.update(cx, |workbench, cx| {
        for index in 1..limit {
            assert!(workbench.open_in_split(
                session(index).id.as_str(),
                vibex_desktop_model::SplitDirection::Horizontal,
                cx,
            ));
        }
        assert_eq!(ad_hoc_pane_count(workbench), limit);

        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let extra = session(limit).id.to_string();
        let outcome = workbench.drop_sidebar_session_on_group_pane(
            &PaneHostKey::AdHoc,
            main,
            &extra,
            std::slice::from_ref(&extra),
            SessionGroupPaneDropRegion::Right,
            cx,
        );
        assert_eq!(outcome, SidebarPaneDropOutcome::PaneLimitReached);
        assert_eq!(ad_hoc_pane_count(workbench), limit);
        assert!(
            workbench
                .ad_hoc_pane_layout
                .as_ref()
                .expect("layout exists")
                .tree
                .pane_containing_session(&extra)
                .is_none(),
            "refused split drop must not leave the session behind as a tab"
        );

        let tab_outcome = workbench.drop_sidebar_session_on_group_pane(
            &PaneHostKey::AdHoc,
            main,
            &extra,
            std::slice::from_ref(&extra),
            SessionGroupPaneDropRegion::Content,
            cx,
        );
        assert_eq!(tab_outcome, SidebarPaneDropOutcome::Applied);
        assert_eq!(ad_hoc_pane_count(workbench), limit);
        assert_eq!(
            workbench
                .ad_hoc_pane_layout
                .as_ref()
                .expect("layout exists")
                .tree
                .pane_containing_session(&extra)
                .as_deref(),
            Some(main)
        );
    });

    let source = crate::app::app_source();
    let pane_renderer = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("render_session_group_pane should remain inspectable");
    assert_eq!(
        pane_renderer.matches(".disabled(at_pane_limit)").count(),
        2,
        "both Split right and Split down tab menu items must disable at SESSION_GROUP_PANE_LIMIT"
    );
    assert!(pane_renderer.contains("&& !suppress_split_overlay"));
    assert!(pane_renderer.contains("SidebarPaneDropOutcome::PaneLimitReached"));
    assert!(pane_renderer.contains("ad_hoc_split_pane_limit_notice()"));
}

/// Moving focus between panes or tabs of an ad-hoc split never queues a
/// `DesktopUiStateV1` write; the same transitions on a group still do.
#[gpui::test]
fn ad_hoc_focus_transitions_queue_no_ui_state_write(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir should exist");
    let (workbench, cx, _receiver) = fixture(cx, 3);
    workbench.update(cx, |workbench, cx| {
        workbench.ui_writer = Some(ThrottledUiStateWriter::new(
            UiStateStore::new(dir.path().join("desktop-ui-state.json")),
            60_000,
        ));
        let pending = |workbench: &VibexWorkbench| {
            workbench
                .ui_writer
                .as_ref()
                .is_some_and(ThrottledUiStateWriter::has_pending_write)
        };
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let ids: Vec<String> = (0..3).map(|i| session(i).id.to_string()).collect();
        let mut layout = PaneLayout::single_pane(main, &[ids[0].clone(), ids[1].clone()]);
        let right = layout
            .split_with_new_session(
                main,
                &ids[2],
                vibex_desktop_model::SplitDirection::Horizontal,
                "pane-right",
                "split-root",
            )
            .expect("second pane should open");
        layout.focus_pane(main);
        workbench.ad_hoc_pane_layout = Some(layout);
        workbench.selected_session_id = Some(session(0).id);
        assert!(!pending(workbench));

        workbench.sync_session_group_focus(&session(2).id);
        assert_eq!(
            workbench
                .ad_hoc_pane_layout
                .as_ref()
                .map(|l| l.focused_pane_id.as_str()),
            Some(right.as_str())
        );
        assert!(
            !pending(workbench),
            "ad-hoc sync_session_group_focus must not write ui_state"
        );

        workbench.focus_session_group_pane(&PaneHostKey::AdHoc, main, cx);
        assert!(
            !pending(workbench),
            "ad-hoc focus_session_group_pane must not write ui_state"
        );

        workbench
            .ad_hoc_pane_layout
            .as_mut()
            .expect("layout exists")
            .focus_pane(&right);
        workbench.focus_session_group_tab(&PaneHostKey::AdHoc, main, &ids[0], cx);
        assert!(
            !pending(workbench),
            "ad-hoc focus_session_group_tab must not write ui_state"
        );

        workbench.dissolve_ad_hoc_pane_layout();
        group(workbench, 3);
        let group_host = PaneHostKey::Group("team".into());
        workbench
            .pane_layout_mut(&group_host)
            .expect("group layout exists")
            .split_with_new_session(
                main,
                &ids[2],
                vibex_desktop_model::SplitDirection::Horizontal,
                "group-right",
                "group-split",
            );
        workbench.sync_session_group_focus(&session(0).id);
        assert!(
            pending(workbench),
            "group focus transitions must still queue ui_state persistence"
        );
    });
}

/// Opening an ad-hoc split requires a real, visible session in front — not the
/// new-session page and not a hidden/deleted selected session.
#[gpui::test]
fn ad_hoc_open_in_split_rejects_new_session_page_and_hidden_selected_session(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        workbench.new_session_open = true;
        assert_eq!(
            workbench.open_in_split_availability(session(1).id.as_str()),
            OpenInSplitAvailability::NothingToSplitBeside
        );
        assert!(!workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert!(workbench.ad_hoc_pane_layout.is_none());

        workbench.new_session_open = false;
        workbench
            .deleted_session_ids
            .insert(session(0).id.to_string());
        assert_eq!(
            workbench.open_in_split_availability(session(1).id.as_str()),
            OpenInSplitAvailability::NothingToSplitBeside
        );
        assert!(!workbench.open_in_split(
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            cx,
        ));
        assert!(workbench.ad_hoc_pane_layout.is_none());
    });
}

/// Releasing group views must not evict a session view that is still mounted in
/// the active ad-hoc split, while dissolving the split releases it normally.
#[gpui::test]
fn ad_hoc_split_views_survive_group_release_until_dissolved(cx: &mut TestAppContext) {
    let (workbench, cx, _receiver) = fixture(cx, 2);
    workbench.update(cx, |workbench, cx| {
        // Select session 1 first then switch back to session 0 so session 1's
        // view is parked in `session_views` while session 0 is selected.
        workbench.select_session(session(1).id, cx);
        workbench.select_session(session(0).id, cx);
        assert!(workbench.session_views.contains_key(session(1).id.as_str()));

        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let mut layout = PaneLayout::single_pane(main, &[session(0).id.to_string()]);
        layout.split_with_new_session(
            main,
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            "pane-right",
            "split-root",
        );
        workbench.ad_hoc_pane_layout = Some(layout);

        workbench.release_group_session_views(&[session(1).id.to_string()]);
        assert!(
            workbench.session_views.contains_key(session(1).id.as_str()),
            "group release must preserve views still held by the ad-hoc split"
        );

        workbench.dissolve_ad_hoc_pane_layout();
        assert!(
            !workbench.session_views.contains_key(session(1).id.as_str()),
            "dissolving the ad-hoc split releases its non-selected session view"
        );
    });
}

/// The group merge button in the title bar stops left mouse-down propagation so
/// clicking it never initiates a window drag.
#[test]
fn title_bar_group_merge_button_stops_mouse_down_propagation() {
    let source = crate::app::app_source();
    let merge_section = source
        .split_once("render_session_group_team_status(&group, cx)")
        .and_then(|(_, tail)| tail.split_once("Button::new(\"title-session-group-merge\")"))
        .map(|(wrapper, _)| wrapper)
        .expect("title-session-group-merge wrapper should remain inspectable");
    assert!(
        merge_section.contains(".on_mouse_down(MouseButton::Left, |_, _, cx| {"),
        "title-session-group-merge must stop MouseButton::Left propagation"
    );
    assert!(
        merge_section.contains("cx.stop_propagation()"),
        "title-session-group-merge wrapper must call cx.stop_propagation()"
    );
}

/// Transitioning the sidebar, right rail, or preview panel between docked and
/// floating/overlay hosts while exit animations are active must never mount
/// the same view twice in one frame (which panics in debug builds with
/// `Duplicate a11y node id` when accessibility is active).
#[gpui::test]
fn a11y_panel_transitions_never_emit_duplicate_node_ids(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        crate::hint_layer::init(cx);
        cx.set_reduce_motion(false);
    });
    let (sender, _receiver) = sync_mpsc::channel();
    let agent = Arc::new(TeamAgent {
        sessions: (0..2)
            .map(|index| {
                let session = session(index);
                (session.id.to_string(), session)
            })
            .collect(),
        observed: sender,
        received: Mutex::new(Vec::new()),
    });
    let offline = Arc::new(DisconnectedBackend);
    let facade = BackendFacade::new(
        BackendCapabilitySnapshot::disconnected_v1(),
        agent,
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    );
    let mut workbench = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = VibexWorkbench::with_initial_state(
                None,
                DesktopUiStateV1::default(),
                None,
                window,
                cx,
            );
            view.backend = Some(facade);
            view.startup_loading = false;
            view.onboarding.open = false;
            view.runtime_status = RuntimeStatus::Ready;
            view.sessions = vec![session(0)];
            view.sessions_loaded = true;
            view.selected_session_id = Some(session(0).id);
            view.workspaces = vec![(
                ProjectRecord {
                    id: session(0).project_id,
                    name: "Team project".into(),
                    root_path: "/team-test".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                },
                WorkspaceRecord {
                    id: session(0).workspace_id,
                    project_id: session(0).project_id,
                    root_path: "/team-test".into(),
                    mode: WorkspaceMode::CurrentCheckout,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                },
            )];
            view.delegated_sessions
                .insert(session(1).id.to_string(), session(1));
            view.borrow_session_view(&session(0).id);
            view.runtime_selection = Some(selection_state("root-model"));
            view
        });
        workbench = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench.unwrap();
    let window_handle = cx.update(|window, _| window.window_handle());
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.refresh();
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    };

    // Let `with_initial_state`'s deferred `begin_runtime_start` settle before
    // pinning the test workbench to `RuntimeStatus::Ready` so `render_shell`
    // (not `render_runtime_failure`) actually renders.
    cx.run_until_parked();
    cx.simulate_window_resize(window_handle, gpui::size(px(1_440.0), px(900.0)));

    // 1. Initial full workbench draw with motion enabled.
    workbench.update(cx, |workbench, cx| {
        workbench.startup_loading = false;
        workbench.onboarding.open = false;
        workbench.runtime_status = RuntimeStatus::Ready;
        workbench.ui_state.appearance.reduced_motion = false;
        workbench.ui_state.workbench.sidebar_visible = true;
        workbench.ui_state.workbench.preview_visible = true;
        workbench.ui_state.workbench.right_rail_visible = true;
        workbench.right_rail_mode = RightRailMode::Files;
        cx.notify();
    });
    draw(cx);
    if std::env::var("GPUI_A11Y_ACTIVE").is_ok_and(|v| v == "1") {
        cx.update(|window, _| {
            assert!(
                window.is_a11y_active(),
                "expected GPUI_A11Y_ACTIVE=1 to activate window a11y"
            );
        });
    }

    // 2. Collapse inline sidebar AND immediately open hover preview before the
    //    inline exit animation finishes.
    workbench.update(cx, |workbench, cx| {
        workbench.ui_state.workbench.sidebar_visible = false;
        workbench.sidebar_hover_preview_open = true;
        cx.notify();
    });
    draw(cx);

    // 3. Re-dock inline sidebar immediately while floating hover preview is
    //    still open/closing.
    workbench.update(cx, |workbench, cx| {
        workbench.ui_state.workbench.sidebar_visible = true;
        workbench.sidebar_hover_preview_open = false;
        cx.notify();
    });
    draw(cx);

    // 4. Narrow the window so docked right rail and docked preview transition
    //    to floating/overlay while their docked exit animations are active.
    cx.simulate_window_resize(window_handle, gpui::size(px(860.0), px(760.0)));
    workbench.update(cx, |workbench, cx| {
        workbench.preview_overlay_open = true;
        workbench.right_rail_overlay_open = true;
        workbench.sidebar_overlay_open = true;
        cx.notify();
    });
    draw(cx);

    // 5. Widen back so floating/overlay panels re-dock cleanly.
    cx.simulate_window_resize(window_handle, gpui::size(px(1_440.0), px(900.0)));
    workbench.update(cx, |workbench, cx| {
        workbench.preview_overlay_open = false;
        workbench.right_rail_overlay_open = false;
        workbench.sidebar_overlay_open = false;
        cx.notify();
    });
    draw(cx);

    // 6. Render an ad-hoc two-pane split with both sessions mounted.
    workbench.update(cx, |workbench, cx| {
        let main = vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID;
        let mut layout = PaneLayout::single_pane(main, &[session(0).id.to_string()]);
        layout.split_with_new_session(
            main,
            session(1).id.as_str(),
            vibex_desktop_model::SplitDirection::Horizontal,
            "pane-right",
            "split-root",
        );
        workbench.ad_hoc_pane_layout = Some(layout);
        cx.notify();
    });
    draw(cx);

    // 7. Enter Bot mode (mounts nsh-platform-gpui BotSidebarRoot & BotMainRoot)
    //    and transition the sidebar between inline and floating hover preview
    //    while exit animations are still active.
    workbench.update(cx, |workbench, cx| {
        workbench.ad_hoc_pane_layout = None;
        workbench.enter_bot_mode(cx);
        workbench.ui_state.workbench.sidebar_visible = true;
        workbench.sidebar_hover_preview_open = false;
        cx.notify();
    });
    for _ in 0..4 {
        draw(cx);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let baseline_nsh_surfaces = cx.update(|window, cx| {
        assert!(
            workbench.read(cx).bot_shell.nsh_host.is_some(),
            "Bot mode should initialize the NSH sidebar/main host"
        );
        window
            .debug_a11y_tree_json()
            .map(|tree| str::matches(tree.as_str(), "nsh-surface").count())
    });

    // Collapse inline sidebar AND immediately open hover preview in the very
    // next frame (before any exit animation timer can fire). Single-host
    // exclusivity must keep BotSidebarRoot mounted once.
    workbench.update(cx, |workbench, cx| {
        workbench.ui_state.workbench.sidebar_visible = false;
        workbench.sidebar_hover_preview_open = true;
        cx.notify();
    });
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.refresh();
        let _ = window.draw(cx);
    });
    if let Some(expected) = baseline_nsh_surfaces {
        cx.update(|window, _| {
            let tree = window.debug_a11y_tree_json().unwrap_or_default();
            assert_eq!(
                str::matches(tree.as_str(), "nsh-surface").count(),
                expected,
                "inline-to-floating sidebar handoff must not double-mount NSH surfaces"
            );
        });
    }

    // Re-dock inline sidebar immediately in the very next frame while hover
    // preview was open.
    workbench.update(cx, |workbench, cx| {
        workbench.ui_state.workbench.sidebar_visible = true;
        workbench.sidebar_hover_preview_open = false;
        cx.notify();
    });
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        window.refresh();
        let _ = window.draw(cx);
    });
    if let Some(expected) = baseline_nsh_surfaces {
        cx.update(|window, _| {
            let tree = window.debug_a11y_tree_json().unwrap_or_default();
            assert_eq!(
                str::matches(tree.as_str(), "nsh-surface").count(),
                expected,
                "floating-to-inline sidebar handoff must not double-mount NSH surfaces"
            );
        });
    }
    draw(cx);

    // 8. Exercise pending permission actions with duplicate option labels,
    //    plus NewSession (with folder menu open), Management, Usage, and Forge tabs.
    workbench.update(cx, |workbench, cx| {
        workbench.bot_shell.bot_mode = false;
        workbench.ui_state.workbench.active_tab = "agent".to_string();
        workbench.new_session_open = false;
        let sid = session(0).id;
        workbench.timeline.session_id = Some(sid.clone());
        let permission_payload =
            TimelinePayload::PermissionRequest(vibex_core::PermissionRequest {
                id: vibex_core::RequestId::new(),
                session_id: sid.clone(),
                project_id: Some(session(0).project_id),
                workspace_id: Some(session(0).workspace_id),
                provider_request_id: None,
                risk_category: vibex_core::PermissionRiskCategory::Command,
                title: "Run check".into(),
                details: Vec::new(),
                allowed_responses: vec![
                    vibex_core::PermissionResponseKind::Approve,
                    vibex_core::PermissionResponseKind::AlwaysAllowForSession,
                    vibex_core::PermissionResponseKind::Deny,
                ],
                response_options: vec![
                    vibex_core::PermissionResponseOption {
                        option_id: "allow-once".into(),
                        label: "Allow".into(),
                        response: vibex_core::PermissionResponseKind::Approve,
                    },
                    vibex_core::PermissionResponseOption {
                        option_id: "allow-session".into(),
                        label: "Allow".into(),
                        response: vibex_core::PermissionResponseKind::AlwaysAllowForSession,
                    },
                    vibex_core::PermissionResponseOption {
                        option_id: "deny".into(),
                        label: "Deny".into(),
                        response: vibex_core::PermissionResponseKind::Deny,
                    },
                ],
                status: vibex_core::PermissionRequestStatus::Pending,
                requested_at_ms: 1,
                expires_at_ms: None,
            });
        let event = TimelineLiveEvent {
            session_id: sid.clone(),
            sequence: 1,
            item: TimelineItem {
                id: TimelineItemId::new(),
                session_id: sid.clone(),
                sequence: 1,
                timestamp_ms: 1,
                source: TimelineSource::Agent,
                kind: permission_payload.kind(),
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: permission_payload,
            },
        };
        if workbench.borrow_session_view_unweighed(&sid) {
            let _ = workbench.apply_timeline_events_to_borrowed_view(&sid, vec![event], cx);
            workbench.release_session_view_unweighed();
        }
        cx.notify();
    });
    draw(cx);

    workbench.update(cx, |workbench, cx| {
        workbench.new_session_open = true;
        workbench.new_session_folder_menu_open = true;
        cx.notify();
    });
    draw(cx);

    for tab in ["management", "usage", "forge"] {
        workbench.update(cx, |workbench, cx| {
            workbench.new_session_open = false;
            workbench.ui_state.workbench.active_tab = tab.to_string();
            cx.notify();
        });
        draw(cx);
    }
}

#[gpui::test]
async fn cold_session_reentry_while_timeline_load_in_flight_does_not_cancel_load(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 3);
    let cold_id = session(1).id;
    let retry_id = session(2).id;

    workbench.update(cx, |workbench, cx| {
        workbench.select_session_with_history(cold_id.clone(), false, cx);
        assert_eq!(workbench.selected_session_id.as_ref(), Some(&cold_id));
        assert_eq!(workbench.view_session_id.as_ref(), Some(&cold_id));
        assert_eq!(workbench.timeline.session_id, None);
        assert!(workbench.agent_loading);
        assert!(workbench.timeline_load_updates.upgrade().is_some());

        let generation_before = workbench.session_generation;
        // Re-entering `select_session_with_history` (e.g. from `load_agent_overview`)
        // while a cold session's first timeline fetch is still in flight must not
        // bump `session_generation` or cancel the in-flight task.
        workbench.select_session_with_history(cold_id.clone(), false, cx);
        assert_eq!(workbench.session_generation, generation_before);
        assert!(workbench.agent_loading);
        assert!(workbench.timeline_load_updates.upgrade().is_some());
    });

    let Observed::Timeline(fetched_id) = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("cold session load should invoke fetch_timeline once")
    else {
        panic!("expected Observed::Timeline for cold session");
    };
    assert_eq!(fetched_id, cold_id);

    cx.condition(&workbench, |workbench, _| {
        !workbench.agent_loading && workbench.timeline.session_id.as_ref() == Some(&cold_id)
    })
    .await;
    assert!(
        receiver.try_recv().is_err(),
        "re-entry during cold load must not trigger a duplicate timeline fetch"
    );

    // If no load is in flight for a cold session (e.g. a previous task was
    // dropped before populating `timeline.session_id`), re-entering still starts
    // a fresh load.
    workbench.update(cx, |workbench, cx| {
        workbench.select_session_with_history(retry_id.clone(), false, cx);
        let generation_before = workbench.session_generation;
        workbench.agent_load_task = None;
        workbench.timeline_load_updates = Default::default();
        workbench.select_session_with_history(retry_id.clone(), false, cx);
        assert!(
            workbench.session_generation > generation_before,
            "cold session with no in-flight load must still be allowed to retry"
        );
    });
    cx.condition(&workbench, |workbench, _| {
        !workbench.agent_loading && workbench.timeline.session_id.as_ref() == Some(&retry_id)
    })
    .await;
}

#[gpui::test]
async fn cold_side_chat_and_group_pane_placeholder_views_still_trigger_timeline_load(
    cx: &mut TestAppContext,
) {
    let (workbench, cx, receiver) = fixture(cx, 3);
    let borrowed_placeholder_id = session(1).id;
    let stored_placeholder_id = session(2).id;

    workbench.update(cx, |workbench, cx| {
        group(workbench, 3);
        workbench
            .ui_state
            .sidebar
            .organization
            .group_mut("team")
            .unwrap()
            .apply_layout_preset(SessionGroupLayoutPreset::Columns, None, Some(3));
        assert!(
            workbench
                .pinned_session_view_ids()
                .contains(borrowed_placeholder_id.as_str())
        );
        assert!(
            workbench
                .pinned_session_view_ids()
                .contains(stored_placeholder_id.as_str())
        );

        // Stored placeholder view: `timeline.session_id` already stamped while
        // `agent_loading` is still true.
        assert!(!workbench.borrow_session_view_unweighed(&stored_placeholder_id));
        workbench.agent_loading = true;
        workbench.timeline.session_id = Some(stored_placeholder_id.clone());
        workbench.release_session_view_unweighed();
        workbench.ensure_session_group_view_loaded(&stored_placeholder_id, cx);
        assert!(
            workbench
                .session_group_view_loads
                .contains(stored_placeholder_id.as_str()),
            "stored placeholder view with agent_loading=true must still queue a timeline fetch"
        );

        // Borrowed placeholder view: same state on the currently borrowed view.
        assert!(!workbench.borrow_session_view_unweighed(&borrowed_placeholder_id));
        workbench.agent_loading = true;
        workbench.timeline.session_id = Some(borrowed_placeholder_id.clone());
        workbench.ensure_session_group_view_loaded(&borrowed_placeholder_id, cx);
        assert!(
            workbench
                .session_group_view_loads
                .contains(borrowed_placeholder_id.as_str()),
            "borrowed placeholder view with agent_loading=true must still queue a timeline fetch"
        );
        workbench.release_session_view_unweighed();
    });

    let mut fetched = BTreeSet::new();
    for _ in 0..2 {
        let Observed::Timeline(id) = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("placeholder view should fetch its authoritative timeline")
        else {
            panic!("expected Observed::Timeline");
        };
        fetched.insert(id);
    }
    assert_eq!(
        fetched,
        BTreeSet::from([
            borrowed_placeholder_id.clone(),
            stored_placeholder_id.clone()
        ])
    );

    cx.condition(&workbench, |workbench, _| {
        !workbench
            .session_group_view_loads
            .contains(borrowed_placeholder_id.as_str())
            && !workbench
                .session_group_view_loads
                .contains(stored_placeholder_id.as_str())
    })
    .await;

    workbench.update(cx, |workbench, cx| {
        for sid in [&borrowed_placeholder_id, &stored_placeholder_id] {
            let had_view = workbench.borrow_session_view_unweighed(sid);
            assert!(had_view);
            assert!(!workbench.agent_loading);
            assert_eq!(workbench.timeline.session_id.as_ref(), Some(sid));
            workbench.ensure_session_group_view_loaded(sid, cx);
            assert!(
                !workbench.session_group_view_loads.contains(sid.as_str()),
                "settled view must not refetch on subsequent frames"
            );
            workbench.release_session_view_unweighed();
        }
    });
    assert!(receiver.try_recv().is_err());

    // Source-order contract: both pane renderers must queue the load before
    // stamping `self.timeline.session_id` on a fresh placeholder view.
    let app_source = crate::app::app_source();
    let group_pane_body = app_source
        .split_once("    fn render_session_group_pane_content(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_group_pane_with_composer("))
        .map(|(body, _)| body)
        .expect("render_session_group_pane_content should remain inspectable");
    let group_queue_pos = group_pane_body
        .find("self.ensure_session_group_view_loaded(&pane_session_id, cx);")
        .expect("group pane must queue timeline load");
    let group_stamp_pos = group_pane_body
        .find("self.timeline.session_id = Some(pane_session_id.clone());")
        .expect("group pane must stamp placeholder timeline session_id");
    assert!(
        group_queue_pos < group_stamp_pos,
        "render_session_group_pane_content must queue load before stamping timeline.session_id"
    );

    let side_chat_source = include_str!("session_features.rs");
    let side_chat_body = side_chat_source
        .split_once("    pub(super) fn render_side_chat_pane(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    pub(super) fn ensure_selection_translation_overlay_view(")
        })
        .map(|(body, _)| body)
        .expect("render_side_chat_pane should remain inspectable");
    let side_queue_pos = side_chat_body
        .find("self.ensure_session_group_view_loaded(session_id, cx);")
        .expect("side chat pane must queue timeline load");
    let side_stamp_pos = side_chat_body
        .find("self.timeline.session_id = Some(session_id.clone());")
        .expect("side chat pane must stamp placeholder timeline session_id");
    assert!(
        side_queue_pos < side_stamp_pos,
        "render_side_chat_pane must queue load before stamping timeline.session_id"
    );
}
