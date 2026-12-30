//! Request-count tests for the reads the workbench issues on its own against
//! a paired runtime: overview passes, the delegated tree, completion probes,
//! workspace contexts, token usage and the session search index.
//!
//! Every fake here counts the calls it receives, because the contract under
//! test is how many reads reach the authority, not what the UI draws.

use super::*;
use gpui::{TestAppContext, VisualTestContext};
use remote_read_pacing::RemoteReadPacing;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use vibex_backend::{
    BackendCapabilitySnapshot, BackendEventSubscription, BackendFuture, DisconnectedBackend,
    SessionCatalogSync, WorkspaceSummary,
};
use vibex_core::*;

macro_rules! offline_methods {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $result:ty;)*) => {$ (
        fn $name(&self, $($arg: $ty),*) -> BackendFuture<'_, $result> {
            Box::pin(async { Err(BackendError::offline("test_offline", "Not used by this fixture")) })
        }
    )*};
}

/// Raises `max` to `current` when it is higher.
fn record_peak(peak: &AtomicUsize, current: usize) {
    peak.fetch_max(current, Ordering::SeqCst);
}

#[derive(Default)]
struct Counters {
    list_sessions: AtomicUsize,
    catalog_syncs: AtomicUsize,
    catalog_forced: AtomicUsize,
    /// Tokens the workbench committed, in order.
    catalog_commits: Mutex<Vec<u64>>,
    session_trees: AtomicUsize,
    token_usage: AtomicUsize,
    timeline_in_flight: AtomicUsize,
    timeline_peak: AtomicUsize,
}

/// An authority whose reads are counted and, where a test asks, held open.
struct PacedAgent {
    counters: Arc<Counters>,
    /// `list_sessions` waits for one permit per call.
    list_gate: Arc<tokio::sync::Semaphore>,
    /// `fetch_timeline` waits for one permit per call.
    timeline_gate: Arc<tokio::sync::Semaphore>,
    timeline_requests: Arc<Mutex<Vec<FetchTimelineRequest>>>,
    /// The history `fetch_timeline` serves, oldest first.
    history: Arc<Mutex<Vec<TimelineItem>>>,
    /// Catalogue syncs a runtime with `catalog_delta_v1` answers, in order.
    /// Empty behaves like a runtime without it: the default whole listing.
    catalog_script: Arc<Mutex<std::collections::VecDeque<SessionCatalogSync>>>,
}

impl PacedAgent {
    fn new() -> Self {
        Self {
            counters: Arc::new(Counters::default()),
            list_gate: Arc::new(tokio::sync::Semaphore::new(0)),
            timeline_gate: Arc::new(tokio::sync::Semaphore::new(0)),
            timeline_requests: Arc::new(Mutex::new(Vec::new())),
            history: Arc::new(Mutex::new(Vec::new())),
            catalog_script: Arc::new(Mutex::new(std::collections::VecDeque::new())),
        }
    }
}

impl vibex_backend::AgentBackend for PacedAgent {
    fn subscribe(&self) -> BackendResult<Box<dyn BackendEventSubscription>> {
        Err(BackendError::offline("test_offline", "No event stream"))
    }
    fn list_sessions(&self, _archived: bool) -> BackendFuture<'_, Vec<AgentSession>> {
        self.counters.list_sessions.fetch_add(1, Ordering::SeqCst);
        let gate = self.list_gate.clone();
        Box::pin(async move {
            gate.acquire().await.unwrap().forget();
            Ok(vec![session(0)])
        })
    }
    fn sync_session_catalog(&self, force_full: bool) -> BackendFuture<'_, SessionCatalogSync> {
        if force_full {
            self.counters.catalog_forced.fetch_add(1, Ordering::SeqCst);
        }
        match self.catalog_script.lock().unwrap().pop_front() {
            Some(sync) => {
                self.counters.catalog_syncs.fetch_add(1, Ordering::SeqCst);
                // Scripted syncs wait for a permit like `list_sessions`, so a
                // test can hold one on the wire.
                let gate = self.list_gate.clone();
                Box::pin(async move {
                    gate.acquire().await.unwrap().forget();
                    Ok(sync)
                })
            }
            None => {
                Box::pin(
                    async move { Ok(SessionCatalogSync::full(self.list_sessions(false).await?)) },
                )
            }
        }
    }
    fn commit_session_catalog(&self, token: u64) {
        self.counters.catalog_commits.lock().unwrap().push(token);
    }
    fn session_tree(&self, _request: SessionTreeRequest) -> BackendFuture<'_, SessionTreePage> {
        self.counters.session_trees.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(SessionTreePage::default()) })
    }
    fn session_token_usage(
        &self,
        _session_id: VibexSessionId,
    ) -> BackendFuture<'_, Option<AgentTokenUsage>> {
        self.counters.token_usage.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(None) })
    }
    fn open_session(&self, _id: VibexSessionId) -> BackendFuture<'_, AgentSession> {
        Box::pin(async { Err(BackendError::offline("test_offline", "Not used")) })
    }
    fn fetch_timeline(&self, request: FetchTimelineRequest) -> BackendFuture<'_, TimelinePage> {
        self.timeline_requests.lock().unwrap().push(request.clone());
        let counters = self.counters.clone();
        let gate = self.timeline_gate.clone();
        let history = self.history.clone();
        Box::pin(async move {
            let current = counters.timeline_in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            record_peak(&counters.timeline_peak, current);
            gate.acquire().await.unwrap().forget();
            counters.timeline_in_flight.fetch_sub(1, Ordering::SeqCst);
            let after = request.after_sequence.unwrap_or(0);
            let items = history
                .lock()
                .unwrap()
                .iter()
                .filter(|item| request.after_sequence.is_none() || item.sequence > after)
                .cloned()
                .map(|mut item| {
                    item.session_id = request.session_id.clone();
                    item
                })
                .collect::<Vec<_>>();
            Ok(TimelinePage {
                session_id: request.session_id,
                start_sequence: items.first().map(|item| item.sequence),
                end_sequence: items.last().map(|item| item.sequence),
                items,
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
        Box::pin(async { Err(BackendError::offline("test_offline", "Not used")) })
    }
    fn resolve_permission(
        &self,
        _request: MutationRequest<ResolvePermissionRequest>,
    ) -> BackendFuture<'_, TimelineItem> {
        Box::pin(async { Err(BackendError::offline("test_offline", "Not used")) })
    }
    offline_methods! {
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

/// Counts `list_workspaces`; the workspace list itself is never re-read by an
/// overview-driven context refresh.
#[derive(Default)]
struct CountingWorkspaces {
    lists: AtomicUsize,
}

impl vibex_backend::WorkspaceBackend for CountingWorkspaces {
    fn list_workspaces(&self) -> BackendFuture<'_, Vec<WorkspaceSummary>> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(Vec::new()) })
    }
    offline_methods! {
        open_workspace(_request: MutationRequest<OpenWorkspaceRequest>) -> WorkspaceSummary;
        get_workspace(_workspace_id: WorkspaceId) -> WorkspaceSummary;
        delete_workspace(_request: MutationRequest<WorkspaceId>) -> ();
        delete_project(_request: MutationRequest<ProjectId>) -> ();
    }
}

/// Counts the three per-workspace git reads a context costs and how many of
/// them were on the wire at once.
#[derive(Default)]
struct CountingGit {
    reads: Arc<Mutex<Vec<String>>>,
    in_flight: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    succeed_status: Arc<Mutex<std::collections::HashSet<String>>>,
    blocked_workspaces: Arc<Mutex<std::collections::HashSet<String>>>,
    unblock: Arc<tokio::sync::Notify>,
}

impl CountingGit {
    fn read(&self, workspace_id: &WorkspaceId) -> impl Future<Output = ()> + Send + 'static {
        let id = workspace_id.as_str().to_string();
        self.reads.lock().unwrap().push(id.clone());
        let in_flight = self.in_flight.clone();
        let peak = self.peak.clone();
        let blocked = self.blocked_workspaces.clone();
        let unblock = self.unblock.clone();
        async move {
            let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            record_peak(&peak, current);
            loop {
                let notified = unblock.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if !blocked.lock().unwrap().contains(&id) {
                    break;
                }
                notified.await;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
            in_flight.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl vibex_backend::GitBackend for CountingGit {
    fn git_status(&self, workspace_id: WorkspaceId) -> BackendFuture<'_, GitStatusSummary> {
        let read = self.read(&workspace_id);
        let should_succeed = self
            .succeed_status
            .lock()
            .unwrap()
            .contains(workspace_id.as_str());
        Box::pin(async move {
            read.await;
            if should_succeed {
                Ok(GitStatusSummary {
                    workspace_id,
                    repo_path: "/paced-repo".to_string(),
                    branch: Some("main".to_string()),
                    short_commit: Some("abc1234".to_string()),
                    detached: false,
                    dirty: false,
                    staged_count: 0,
                    unstaged_count: 0,
                    untracked_count: 0,
                    changes: Vec::new(),
                    active_operation: None,
                    captured_at_ms: 1,
                })
            } else {
                Err(BackendError::offline("test_offline", "No git"))
            }
        })
    }
    fn git_worktree_eligibility(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitProjectEligibility> {
        let read = self.read(&workspace_id);
        Box::pin(async move {
            read.await;
            Err(BackendError::offline("test_offline", "No git"))
        })
    }
    fn git_worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
    ) -> BackendFuture<'_, GitWorktreeLifecycleSnapshot> {
        let read = self.read(&workspace_id);
        Box::pin(async move {
            read.await;
            Err(BackendError::offline("test_offline", "No git"))
        })
    }
    offline_methods! {
        git_diff(_request: GitDiffRequest) -> GitDiffResponse;
        git_worktree_create(_request: MutationRequest<GitWorktreeCreateRequest>) -> GitWorktreeCreateResult;
        git_worktree_readiness(_workspace_id: WorkspaceId) -> Option<GitWorktreeReadinessRecord>;
        git_worktree_set_readiness(_request: MutationRequest<GitWorktreeReadinessRequest>) -> GitWorktreeReadinessRecord;
        git_worktree_merge_plan(_request: GitWorktreeMergeRequest) -> GitWorktreeMergePlan;
        git_worktree_merge(_request: MutationRequest<GitWorktreeMergeRequest>) -> GitWorktreeOperationRecord;
        git_worktree_resolve_conflict(_request: MutationRequest<GitWorktreeConflictResolveRequest>) -> GitWorktreeOperationRecord;
        git_worktree_stage_conflicts(_request: MutationRequest<GitWorktreeConflictStageRequest>) -> GitWorktreeOperationRecord;
        git_worktree_bind_assistance_session(_request: MutationRequest<GitWorktreeAssistanceSessionRequest>) -> GitWorktreeOperationRecord;
        git_worktree_continue_merge(_request: MutationRequest<GitWorktreeOperationRequest>) -> GitWorktreeOperationRecord;
        git_worktree_abort_merge(_request: MutationRequest<GitWorktreeOperationRequest>) -> GitWorktreeOperationRecord;
        git_worktree_archive_preflight(_request: GitWorktreeArchiveRequest) -> GitWorktreeDestructivePreflight;
        git_worktree_archive(_request: MutationRequest<GitWorktreeArchiveRequest>) -> GitWorktreeOperationRecord;
        git_worktree_restore_preflight(_request: GitWorktreeRestoreRequest) -> GitWorktreeDestructivePreflight;
        git_worktree_restore(_request: MutationRequest<GitWorktreeRestoreRequest>) -> GitWorktreeOperationRecord;
        git_worktree_discard_preflight(_request: GitWorktreeDiscardRequest) -> GitWorktreeDestructivePreflight;
        git_worktree_discard(_request: MutationRequest<GitWorktreeDiscardRequest>) -> GitWorktreeOperationRecord;
        stage(_request: MutationRequest<GitStageRequest>) -> GitStatusSummary;
        unstage(_request: MutationRequest<GitStageRequest>) -> GitStatusSummary;
        commit(_request: MutationRequest<GitCommitRequest>) -> GitCommitResult;
        git_history(_request: GitHistoryRequest) -> GitHistoryResponse;
        git_commit_detail(_request: GitCommitDetailRequest) -> GitCommitDetail;
        git_branch_list(_workspace_id: WorkspaceId) -> GitBranchListResponse;
        git_worktree_rename_branch(_workspace_id: WorkspaceId, _new_branch: String) -> ();
        git_revert(_request: MutationRequest<GitStageRequest>) -> GitStatusSummary;
        git_remote_action(_request: MutationRequest<GitRemoteActionRequest>) -> GitRemoteActionResult;
    }
}

fn workspace_record(index: usize) -> (ProjectRecord, WorkspaceRecord) {
    let project_id = ProjectId::parse(format!("project_paced_{index}")).unwrap();
    (
        ProjectRecord {
            id: project_id.clone(),
            name: format!("Project {index}"),
            root_path: format!("/paced-{index}"),
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        WorkspaceRecord {
            id: WorkspaceId::parse(format!("workspace_paced_{index}")).unwrap(),
            project_id,
            root_path: format!("/paced-{index}"),
            mode: WorkspaceMode::CurrentCheckout,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
    )
}

fn session(index: usize) -> AgentSession {
    let (project, workspace) = workspace_record(index % 3);
    AgentSession {
        id: VibexSessionId::parse(format!("session_paced_{index}")).unwrap(),
        title: format!("Session {index}"),
        project_id: project.id,
        workspace_id: workspace.id,
        workspace_root: workspace.root_path,
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state: AgentSessionState::Idle,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 1,
        updated_at_ms: 10 + index as i64,
        last_message_at_ms: 10 + index as i64,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: SessionTransport::Acp,
        terminal: None,
    }
}

fn timeline_item(sequence: i64, payload: TimelinePayload) -> TimelineItem {
    TimelineItem {
        id: TimelineItemId::parse(format!("timeline_paced-{sequence}")).unwrap(),
        session_id: VibexSessionId::parse("session_paced_0").unwrap(),
        sequence,
        timestamp_ms: sequence,
        source: if matches!(payload, TimelinePayload::UserMessage(_)) {
            TimelineSource::User
        } else {
            TimelineSource::Agent
        },
        kind: payload.kind(),
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: TimelinePayloadDepth::Summary,
        payload,
    }
}

fn user_message(sequence: i64, text: &str) -> TimelineItem {
    timeline_item(
        sequence,
        TimelinePayload::UserMessage(UserMessagePayload {
            text: text.into(),
            attachments: Vec::new(),
            ..Default::default()
        }),
    )
}

fn final_answer(sequence: i64, text: &str) -> TimelineItem {
    timeline_item(
        sequence,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text: text.into(),
            is_final: true,
        }),
    )
}

struct Host;

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct Fixture<'a> {
    workbench: Entity<VibexWorkbench>,
    cx: &'a mut VisualTestContext,
    agent: Arc<PacedAgent>,
    workspaces: Arc<CountingWorkspaces>,
    git: Arc<CountingGit>,
}

fn fixture(cx: &mut TestAppContext, pacing: Option<RemoteReadPacing>) -> Fixture<'_> {
    fixture_with_route(cx, pacing.map(RemoteRoute::fixed))
}

fn fixture_with_route(cx: &mut TestAppContext, route: Option<RemoteRoute>) -> Fixture<'_> {
    // Backend calls complete on Tokio's executor.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        cx.set_reduce_motion(true);
    });
    let agent = Arc::new(PacedAgent::new());
    let workspaces = Arc::new(CountingWorkspaces::default());
    let git = Arc::new(CountingGit::default());
    let offline = Arc::new(DisconnectedBackend);
    let facade = BackendFacade::new(
        BackendCapabilitySnapshot::desktop_native_v1(),
        agent.clone(),
        workspaces.clone(),
        offline.clone(),
        git.clone(),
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
            view.remote_reads.route = route;
            view.sessions_loaded = true;
            view
        });
        workbench = Some(view.clone());
        let host = cx.new(|_| Host);
        Root::new(host, window, cx)
    });
    Fixture {
        workbench: workbench.unwrap(),
        cx,
        agent,
        workspaces,
        git,
    }
}

/// Drives the workbench and Tokio until `ready` holds.
fn pump_until(cx: &mut VisualTestContext, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    for _ in 0..400 {
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the condition never held");
}

/// Whether the root page of the delegated tree is off the wire.
///
/// The fake counts a tree read when the authority is called, on Tokio, before
/// its answer is back on the workbench; until then the page stays in flight and
/// a pass started meanwhile skips it, waiting a whole interval for the next
/// one. A test that advances the clock to wake the next pass must first see the
/// previous one land, or that pass is skipped and no further tick comes.
fn delegated_root_landed(cx: &mut VisualTestContext, workbench: &Entity<VibexWorkbench>) -> bool {
    workbench.read_with(cx, |workbench, _| {
        workbench
            .delegated_pages
            .get(&None)
            .is_some_and(|page| !page.in_flight)
    })
}

/// Lets anything a test does not expect have its chance to happen.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..10 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A burst of sidebar invalidations used to abort and restart the overview
/// once per invalidation, so a pass never finished while Agents streamed and
/// every abandoned pass still cost the authority its reads. Now the pass in
/// flight finishes and the burst costs one follow-up, spaced by the route's
/// minimum interval.
#[gpui::test]
async fn invalidations_during_an_overview_cost_one_follow_up_pass(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let lists = |agent: &PacedAgent| agent.counters.list_sessions.load(Ordering::SeqCst);

    workbench.update(cx, |workbench, cx| {
        workbench.request_agent_overview_refresh(AgentOverviewTrigger::Invalidated, cx);
    });
    pump_until(cx, |_| lists(&agent) == 1);
    for _ in 0..20 {
        workbench.update(cx, |workbench, cx| {
            workbench.request_agent_overview_refresh(AgentOverviewTrigger::Invalidated, cx);
        });
    }
    settle(cx);
    assert_eq!(
        lists(&agent),
        1,
        "no invalidation restarts the pass in flight"
    );

    // The first pass answers; the follow-up waits out the Direct interval.
    agent.list_gate.add_permits(1);
    pump_until(cx, |cx| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.overview.in_flight()
        })
    });
    settle(cx);
    assert_eq!(
        lists(&agent),
        1,
        "the follow-up honours the minimum interval"
    );
    cx.executor()
        .advance_clock(remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT);
    pump_until(cx, |_| lists(&agent) == 2);
    agent.list_gate.add_permits(1);
    pump_until(cx, |cx| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.overview.in_flight()
        })
    });
    cx.executor().advance_clock(Duration::from_secs(10));
    settle(cx);
    assert_eq!(
        lists(&agent),
        2,
        "twenty-one invalidations cost two overview passes"
    );
}

/// Against a runtime with catalogue revisions, a sidebar invalidation for a
/// changed session row costs one catalogue read and nothing else: the
/// workspace list and the sidebar organisation are re-read only when the change
/// touched them. The revision is committed only after the pass installed what
/// the change flagged, and a pass this shell asks for itself reads whole.
#[gpui::test]
async fn a_catalogue_delta_pass_reads_only_what_the_change_touched(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        workspaces,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let counter = |value: &AtomicUsize| value.load(Ordering::SeqCst);
    let commits = |agent: &PacedAgent| agent.counters.catalog_commits.lock().unwrap().clone();
    let mut renamed = session(1);
    renamed.title = "Renamed elsewhere".to_string();
    let rows = vec![session(0), renamed, session(2)];
    let delta = |token: u64, workspaces_changed: bool, sidebar_changed: bool| SessionCatalogSync {
        sessions: rows.clone(),
        full: false,
        sessions_changed: true,
        sidebar_changed,
        workspaces_changed,
        commit_token: Some(token),
    };
    agent.catalog_script.lock().unwrap().extend([
        delta(1, false, false),
        delta(2, true, false),
        delta(3, false, true),
    ]);
    agent.list_gate.add_permits(3);
    workbench.update(cx, |workbench, _| {
        workbench.workspaces = (0..3).map(workspace_record).collect();
        // An earlier pass installed the Agent and Profile catalogue, so these
        // passes are light (this fixture's management backend is offline).
        workbench.remote_reads.overview_catalog_loaded = true;
    });
    let settled = |cx: &mut VisualTestContext, syncs: usize| {
        counter(&agent.counters.catalog_syncs) == syncs
            && workbench.read_with(cx, |workbench, _| {
                !workbench.remote_reads.overview.in_flight()
            })
    };
    let invalidate = |cx: &mut VisualTestContext| {
        cx.executor()
            .advance_clock(remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT);
        workbench.update(cx, |workbench, cx| {
            workbench.request_agent_overview_refresh(AgentOverviewTrigger::Invalidated, cx);
        });
    };

    invalidate(cx);
    pump_until(cx, |cx| settled(cx, 1));
    settle(cx);
    assert_eq!(
        counter(&agent.counters.list_sessions),
        0,
        "no whole listing"
    );
    assert_eq!(counter(&workspaces.lists), 0, "no workspace changed");
    assert_eq!(counter(&agent.counters.catalog_forced), 0);
    assert_eq!(commits(&agent), [1], "an installed pass commits");
    workbench.read_with(cx, |workbench, _| {
        assert!(
            workbench
                .sessions
                .iter()
                .any(|session| session.title == "Renamed elsewhere"),
            "the delta's rows are installed"
        );
    });

    invalidate(cx);
    pump_until(cx, |cx| settled(cx, 2));
    settle(cx);
    assert_eq!(
        counter(&workspaces.lists),
        1,
        "a workspace change re-reads the list"
    );
    assert_eq!(commits(&agent), [1, 2]);

    // The sidebar organisation is re-read when the change touched it. This
    // fixture's sidebar is offline, so the read fails and the pass does not
    // commit: the next pass reads whole rather than trusting a stale
    // organisation. (This fixture's workspace list reads empty, so the held
    // list is put back first.)
    workbench.update(cx, |workbench, _| {
        workbench.workspaces = (0..3).map(workspace_record).collect();
    });
    invalidate(cx);
    pump_until(cx, |cx| settled(cx, 3));
    settle(cx);
    assert_eq!(counter(&workspaces.lists), 1);
    assert_eq!(
        commits(&agent),
        [1, 2],
        "an uninstalled projection is not committed"
    );

    // A pass superseded by a direct one (its generation is stale when it
    // lands) installs nothing and commits nothing; the direct pass reads
    // whole and commits its own read.
    agent
        .catalog_script
        .lock()
        .unwrap()
        .extend([delta(4, false, false), delta(5, true, true)]);
    workbench.update(cx, |workbench, _| {
        workbench.workspaces = (0..3).map(workspace_record).collect();
    });
    invalidate(cx);
    pump_until(cx, |_| counter(&agent.counters.catalog_syncs) == 4);
    workbench.update(cx, |workbench, cx| workbench.load_agent_overview(cx));
    pump_until(cx, |_| counter(&agent.counters.catalog_syncs) == 5);
    assert_eq!(counter(&agent.counters.catalog_forced), 1);
    agent.list_gate.add_permits(2);
    pump_until(cx, |cx| settled(cx, 5));
    settle(cx);
    assert!(
        !commits(&agent).contains(&4),
        "the superseded pass committed: {:?}",
        commits(&agent)
    );
}

/// The catalogue mirror is shared by everything on a runtime's transport, but
/// only the focal pump drives the overview that consumes it. The pooled
/// sidebar pump refreshes the multi-runtime sidebar from its own reads, so it
/// subscribes plainly and sees every `sidebar` event (the client test
/// `only_the_catalogue_consumer_skips_held_sidebar_events` pins what each
/// subscription passes on).
#[test]
fn only_the_focal_pump_may_skip_held_sidebar_events() {
    let source = crate::app::app_source();
    let body = |start: &str| {
        let tail = source
            .split_once(start)
            .map(|(_, tail)| tail)
            .expect("the pump should remain inspectable");
        &tail[..tail.find("\n    fn ").unwrap_or(tail.len())]
    };
    let pooled = body("    fn ensure_pooled_sidebar_pump(");
    assert!(pooled.contains("pump_backend.subscribe()"));
    assert!(!pooled.contains("subscribe_session_catalog_consumer"));
    let focal = body("    fn attach_remote_event_stream(");
    assert!(focal.contains("pump_backend.subscribe_session_catalog_consumer()"));
}

/// A pairing with Direct and Relay candidates is not relay-only, yet it fails
/// over to the Relay off-network. The follow-up an invalidation queues is
/// spaced by the route the transport is on when it is scheduled.
#[gpui::test]
async fn overview_follow_ups_are_paced_by_the_active_route(cx: &mut TestAppContext) {
    let relay = Arc::new(AtomicBool::new(false));
    let probe = relay.clone();
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture_with_route(
        cx,
        Some(RemoteRoute::new(move || probe.load(Ordering::SeqCst))),
    );
    let lists = |agent: &PacedAgent| agent.counters.list_sessions.load(Ordering::SeqCst);
    let request = |workbench: &Entity<VibexWorkbench>, cx: &mut VisualTestContext| {
        workbench.update(cx, |workbench, cx| {
            workbench.request_agent_overview_refresh(AgentOverviewTrigger::Invalidated, cx);
        });
    };
    let settled = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.overview.in_flight()
        })
    };

    request(&workbench, cx);
    pump_until(cx, |_| lists(&agent) == 1);
    request(&workbench, cx);
    // The Direct candidates dropped while the pass was on the wire.
    relay.store(true, Ordering::SeqCst);
    agent.list_gate.add_permits(1);
    pump_until(cx, settled);
    cx.executor()
        .advance_clock(remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT);
    settle(cx);
    assert_eq!(
        lists(&agent),
        1,
        "a Relay route does not get the Direct cadence"
    );
    cx.executor().advance_clock(
        remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_RELAY
            - remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT,
    );
    pump_until(cx, |_| lists(&agent) == 2);
    agent.list_gate.add_permits(1);
    pump_until(cx, settled);

    // Back on the LAN, the next follow-up runs at the Direct cadence again.
    relay.store(false, Ordering::SeqCst);
    cx.executor()
        .advance_clock(remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_RELAY);
    request(&workbench, cx);
    pump_until(cx, |_| lists(&agent) == 3);
    request(&workbench, cx);
    agent.list_gate.add_permits(1);
    pump_until(cx, settled);
    cx.executor()
        .advance_clock(remote_read_pacing::REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT);
    pump_until(cx, |_| lists(&agent) == 4);
    agent.list_gate.add_permits(1);
    pump_until(cx, settled);
}

/// A direct pass that reads the catalogue answers a reconnect queued behind
/// it, so the coalesced follow-up stays a light pass.
#[gpui::test]
async fn a_direct_full_pass_clears_a_queued_catalogue_request(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    agent.list_gate.add_permits(100);
    workbench.update(cx, |workbench, cx| {
        workbench.remote_reads.overview_catalog_loaded = true;
        workbench.remote_reads.overview_needs_catalog = true;
        workbench.load_agent_overview(cx);
        assert!(
            !workbench.remote_reads.overview_needs_catalog,
            "the direct pass already reads the catalogue"
        );
    });
    pump_until(cx, |cx| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.overview.in_flight()
        })
    });

    // A light pass leaves a queued catalogue request for a later pass.
    workbench.update(cx, |workbench, cx| {
        workbench.remote_reads.overview_needs_catalog = true;
        workbench.remote_reads.overview_light_next = true;
        workbench.load_agent_overview(cx);
        assert!(workbench.remote_reads.overview_needs_catalog);
    });
}

/// A git change made from another client (a commit, checkout or stage on a
/// phone) touches no session, so only the authority's git invalidation says
/// the branch and dirty badges are stale.
#[gpui::test]
async fn a_remote_git_invalidation_rereads_workspace_contexts(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        workspaces,
        git,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let records = (0..3).map(workspace_record).collect::<Vec<_>>();
    let reads = |git: &CountingGit| git.reads.lock().unwrap().len();
    let settled = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.workspace_contexts.in_flight()
        })
    };
    workbench.update(cx, |workbench, cx| {
        workbench.workspaces = records.clone();
        workbench.sessions = (0..3).map(session).collect();
        workbench.refresh_workspace_contexts_after_overview(cx);
    });
    pump_until(cx, |cx| settled(cx) && reads(&git) == 3 * records.len());
    cx.executor()
        .advance_clock(remote_read_pacing::WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL);
    workbench.update(cx, |workbench, cx| {
        workbench.refresh_workspace_contexts_after_overview(cx);
    });
    settle(cx);
    assert_eq!(
        reads(&git),
        3 * records.len(),
        "an overview with no session activity reads no git state"
    );

    assert!(backend_event_invalidates_git(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Git)
    ));
    assert!(backend_event_invalidates_git(&BackendEvent::Lagged {
        stream: vibex_backend::BackendEventStream::Fanout,
        skipped: 0,
        refetch: vibex_backend::BackendRefetch {
            session_id: None,
            timeline: false,
            runtime: false,
            runtime_selection: false,
            projection: Some(BackendProjection::Git),
        },
        observed_live: false,
    }));
    assert!(!backend_event_invalidates_git(
        &BackendEvent::ProjectionInvalidated(BackendProjection::Sidebar)
    ));
    workbench.update(cx, |workbench, cx| {
        workbench.apply_runtime_ui_signals(vec![RuntimeUiSignal::GitInvalidated], cx);
    });
    pump_until(cx, |cx| settled(cx) && reads(&git) == 6 * records.len());
    assert_eq!(
        workspaces.lists.load(Ordering::SeqCst),
        0,
        "the workspace list is the overview's"
    );

    // A burst of git invalidations is paced like any other context refresh.
    for _ in 0..10 {
        workbench.update(cx, |workbench, cx| {
            workbench.apply_runtime_ui_signals(vec![RuntimeUiSignal::GitInvalidated], cx);
        });
    }
    settle(cx);
    assert_eq!(reads(&git), 6 * records.len());
    cx.executor()
        .advance_clock(remote_read_pacing::WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL);
    pump_until(cx, |cx| settled(cx) && reads(&git) == 9 * records.len());
    cx.executor()
        .advance_clock(remote_read_pacing::WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL * 3);
    settle(cx);
    assert_eq!(reads(&git), 9 * records.len(), "one trailing refresh");
}

/// The ownership tree of a paired runtime is refreshed by what changes it,
/// not by a three-second timer.
#[gpui::test]
async fn the_remote_delegated_tree_is_not_polled_every_three_seconds(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let trees = |agent: &PacedAgent| agent.counters.session_trees.load(Ordering::SeqCst);
    workbench.update(cx, |workbench, cx| workbench.refresh_delegated_sessions(cx));
    pump_until(cx, |cx| {
        trees(&agent) == 1 && delegated_root_landed(cx, &workbench)
    });

    for _ in 0..20 {
        cx.executor().advance_clock(DELEGATED_REFRESH_INTERVAL);
        settle(cx);
    }
    assert_eq!(
        trees(&agent),
        1,
        "a minute of quiet costs the paired runtime no tree reads"
    );

    // A completed overview walks the tree at once when the interval allows;
    // the ones that land inside the interval wake one trailing pass.
    for _ in 0..5 {
        workbench.update(cx, |workbench, cx| workbench.request_delegated_refresh(cx));
    }
    pump_until(cx, |cx| {
        trees(&agent) == 2 && delegated_root_landed(cx, &workbench)
    });
    settle(cx);
    assert_eq!(trees(&agent), 2, "the burst walks once now");
    cx.executor()
        .advance_clock(remote_read_pacing::DELEGATED_REMOTE_MIN_INTERVAL);
    pump_until(cx, |_| trees(&agent) == 3);
    cx.executor()
        .advance_clock(remote_read_pacing::DELEGATED_REMOTE_MIN_INTERVAL * 3);
    settle(cx);
    assert_eq!(trees(&agent), 3, "and once more when the interval allows");
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.delegated_refresh_interval()),
        DELEGATED_REMOTE_FALLBACK_INTERVAL
    );
}

/// The embedded runtime answers in process and keeps its short cadence.
#[gpui::test]
async fn the_embedded_delegated_tree_keeps_its_cadence(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, None);
    let trees = |agent: &PacedAgent| agent.counters.session_trees.load(Ordering::SeqCst);
    workbench.update(cx, |workbench, cx| workbench.refresh_delegated_sessions(cx));
    // The tick must find the first pass landed; see `delegated_root_landed`.
    pump_until(cx, |cx| {
        trees(&agent) == 1 && delegated_root_landed(cx, &workbench)
    });
    cx.executor().advance_clock(DELEGATED_REFRESH_INTERVAL);
    pump_until(cx, |_| trees(&agent) == 2);
}

/// Every enabled idle session is probed on connect. The probes share four
/// permits, read one byte-bounded turn instead of 500 items, and a session
/// whose revision is already judged is not probed again.
#[gpui::test]
async fn auto_continue_probes_are_capped_small_and_not_repeated(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let sessions = (0..10).map(session).collect::<Vec<_>>();
    // Every probe is held on the wire until the gate opens.
    *agent.history.lock().unwrap() = vec![final_answer(1, "Done.")];
    let requests = |agent: &PacedAgent| agent.timeline_requests.lock().unwrap().len();
    workbench.update(cx, |workbench, cx| {
        workbench.sessions = sessions.clone();
        for session in &sessions {
            workbench
                .auto_continue_session_ids
                .insert(session.id.as_str().to_string());
        }
        for session in &sessions {
            workbench.sync_auto_continue_for_session(&session.id, cx);
        }
    });
    pump_until(cx, |_| {
        requests(&agent) == AUTO_CONTINUE_PROBE_CONCURRENCY_FOR_TEST
    });
    settle(cx);
    assert_eq!(
        requests(&agent),
        AUTO_CONTINUE_PROBE_CONCURRENCY_FOR_TEST,
        "only four probes reach the authority at once"
    );
    agent.timeline_gate.add_permits(100);
    pump_until(cx, |_| requests(&agent) == sessions.len());
    pump_until(cx, |cx| {
        workbench.read_with(cx, |workbench, _| {
            workbench.auto_continue_probe_tasks.is_empty()
        })
    });
    assert!(
        agent.counters.timeline_peak.load(Ordering::SeqCst)
            <= AUTO_CONTINUE_PROBE_CONCURRENCY_FOR_TEST
    );
    for request in agent.timeline_requests.lock().unwrap().iter() {
        assert_eq!(request.max_turns, Some(1));
        assert_eq!(request.max_bytes, Some(AUTO_CONTINUE_PROBE_MAX_BYTES));
        assert!(request.limit <= AUTO_CONTINUE_PROBE_PAGE_LIMIT);
    }

    // The next overview re-syncs every session at the same revision.
    workbench.update(cx, |workbench, cx| {
        for session in &sessions {
            workbench.sync_auto_continue_for_session(&session.id, cx);
        }
    });
    cx.executor()
        .advance_clock(AUTO_CONTINUE_PROBE_RETRY_BACKOFF * 4);
    settle(cx);
    assert_eq!(
        requests(&agent),
        sessions.len(),
        "a judged revision is not probed again"
    );
}

const AUTO_CONTINUE_PROBE_CONCURRENCY_FOR_TEST: usize =
    remote_read_pacing::AUTO_CONTINUE_PROBE_CONCURRENCY;

/// An overview against a paired runtime refreshes only the workspace
/// contexts it made stale, takes the list from the overview, reads a few
/// workspaces at a time, and waits out its interval between refreshes.
#[gpui::test]
async fn workspace_contexts_refresh_only_what_changed_and_are_throttled(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        workspaces,
        git,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let records = (0..6).map(workspace_record).collect::<Vec<_>>();
    let reads = |git: &CountingGit| git.reads.lock().unwrap().len();
    let settled = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.workspace_contexts.in_flight()
        })
    };
    workbench.update(cx, |workbench, cx| {
        workbench.workspaces = records.clone();
        workbench.sessions = (0..3).map(session).collect();
        workbench.refresh_workspace_contexts_after_overview(cx);
    });
    pump_until(cx, |cx| settled(cx) && reads(&git) == 3 * records.len());
    assert_eq!(
        workspaces.lists.load(Ordering::SeqCst),
        0,
        "the overview already read the workspace list"
    );
    assert!(
        git.peak.load(Ordering::SeqCst) <= WORKSPACE_CONTEXT_READ_CONCURRENCY,
        "workspaces are read a few at a time"
    );
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.workspace_contexts.len()),
        records.len()
    );

    // An overview that changed nothing reads nothing.
    workbench.update(cx, |workbench, cx| {
        workbench.refresh_workspace_contexts_after_overview(cx);
    });
    settle(cx);
    assert_eq!(reads(&git), 3 * records.len());

    // A session worked in one workspace: only that one is read, and only once
    // the interval allows.
    workbench.update(cx, |workbench, cx| {
        workbench.sessions[1].updated_at_ms += 100;
        workbench.refresh_workspace_contexts_after_overview(cx);
        workbench.refresh_workspace_contexts_after_overview(cx);
    });
    settle(cx);
    assert_eq!(reads(&git), 3 * records.len(), "the refresh is throttled");
    cx.executor()
        .advance_clock(remote_read_pacing::WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL);
    pump_until(cx, |cx| settled(cx) && reads(&git) == 3 * records.len() + 3);
    let changed = session(1).workspace_id.as_str().to_string();
    assert!(
        git.reads.lock().unwrap()[3 * records.len()..]
            .iter()
            .all(|id| *id == changed),
        "only the workspace a session worked in is re-read"
    );
}

/// Runtime events arrive for every ACP message while the selected session
/// streams; its token usage is read at most once per window, plus one
/// trailing read so the last value lands.
#[gpui::test]
async fn remote_token_usage_reads_are_throttled(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let reads = |agent: &PacedAgent| agent.counters.token_usage.load(Ordering::SeqCst);
    let selected = session(0);
    workbench.update(cx, |workbench, _| {
        workbench.sessions = vec![selected.clone()];
        workbench.selected_session_id = Some(selected.id.clone());
    });
    workbench.update(cx, |workbench, cx| {
        workbench.refresh_agent_token_usage(&selected.id, cx);
    });
    pump_until(cx, |_| reads(&agent) == 1);
    for _ in 0..3 {
        for _ in 0..50 {
            workbench.update(cx, |workbench, cx| {
                workbench.refresh_agent_token_usage(&selected.id, cx);
            });
        }
        settle(cx);
    }
    assert_eq!(
        reads(&agent),
        1,
        "a stream of events is one read per window"
    );
    cx.executor()
        .advance_clock(remote_read_pacing::REMOTE_TOKEN_USAGE_MIN_INTERVAL);
    pump_until(cx, |_| reads(&agent) == 2);
    cx.executor()
        .advance_clock(remote_read_pacing::REMOTE_TOKEN_USAGE_MIN_INTERVAL * 5);
    settle(cx);
    assert_eq!(reads(&agent), 2, "the trailing read is the last one");
}

/// The search index is built on the first query, not on palette open, and a
/// session that changed since it was indexed is re-read from its newest
/// indexed turn, in byte-bounded pages.
#[gpui::test]
async fn the_session_search_index_is_lazy_and_incremental(cx: &mut TestAppContext) {
    let Fixture {
        workbench,
        cx,
        agent,
        ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let indexed = session(0);
    agent.timeline_gate.add_permits(1_000);
    *agent.history.lock().unwrap() = vec![
        user_message(1, "first question"),
        final_answer(2, "first answer"),
        user_message(3, "second question"),
        final_answer(4, "second answer"),
    ];
    workbench.update(cx, |workbench, _| {
        workbench.sessions = vec![indexed.clone()];
    });
    cx.update(|window, cx| {
        workbench.update(cx, |workbench, cx| {
            workbench.open_command_palette(window, cx)
        });
    });
    settle(cx);
    assert!(
        agent.timeline_requests.lock().unwrap().is_empty(),
        "opening the palette reads no history"
    );

    workbench.update(cx, |workbench, cx| {
        workbench.on_command_palette_query_changed("answer".into(), cx);
    });
    let index_ready = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            workbench.session_search_index_task.is_none()
                && workbench
                    .session_search_index
                    .contains_key(indexed.id.as_str())
        })
    };
    pump_until(cx, index_ready);
    {
        let requests = agent.timeline_requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].after_sequence, Some(0));
        assert_eq!(
            requests[0].max_bytes,
            Some(SESSION_SEARCH_INDEX_PAGE_MAX_BYTES)
        );
    }
    workbench.read_with(cx, |workbench, _| {
        let entry = &workbench.session_search_index[indexed.id.as_str()];
        assert_eq!(entry.resume_from_sequence, Some(3));
        assert!(
            entry
                .documents
                .iter()
                .any(|document| document.text.contains("first answer"))
        );
    });

    // The session moved on: its newest turn grew and a new one started.
    agent.history.lock().unwrap().extend([
        user_message(5, "third question"),
        final_answer(6, "third answer"),
    ]);
    workbench.update(cx, |workbench, cx| {
        workbench.sessions[0].updated_at_ms += 1;
        workbench.on_command_palette_query_changed("answers".into(), cx);
    });
    pump_until(cx, |cx| {
        index_ready(cx)
            && workbench.read_with(cx, |workbench, _| {
                workbench.session_search_index[indexed.id.as_str()].resume_from_sequence == Some(5)
            })
    });
    let requests = agent.timeline_requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2, "one delta page, not the whole history");
    assert_eq!(
        requests[1].after_sequence,
        Some(2),
        "the delta resumes at the newest indexed user message"
    );
    workbench.read_with(cx, |workbench, _| {
        let texts = workbench.session_search_index[indexed.id.as_str()]
            .documents
            .iter()
            .map(|document| document.text.clone())
            .collect::<Vec<_>>();
        for expected in [
            "first answer",
            "second answer",
            "third answer",
            "third question",
        ] {
            assert_eq!(
                texts.iter().filter(|text| text.contains(expected)).count(),
                1,
                "{expected} is indexed exactly once: {texts:?}"
            );
        }
    });
}

/// A completion probe reads one turn within 128 KiB. A turn whose tool output
/// alone is larger than that is cut by the authority's own windowing, newest
/// rows first, so the page loses the user message that opens the turn. The
/// verdict must still come from what the page kept instead of falling to
/// `None`, which would spend the retry budget re-reading the same page.
#[test]
fn a_probe_of_a_turn_larger_than_its_byte_budget_still_judges_the_turn() {
    let path = std::env::temp_dir().join(format!(
        "vibex-desktop-probe-budget-{}.db",
        RequestId::new().as_str()
    ));
    let mut conn = vibex_db::open_database(&path).unwrap();
    vibex_db::apply_migrations(&mut conn).unwrap();
    let workspace_root = std::env::temp_dir().join("vibex-desktop-probe-budget");
    let (_project, workspace) = vibex_db::WorkspaceRepository::ensure(
        &conn,
        &workspace_root,
        WorkspaceMode::CurrentCheckout,
    )
    .unwrap();
    let oversized_output = "x".repeat(AUTO_CONTINUE_PROBE_MAX_BYTES as usize * 2);
    let tool_call = |output: &str| {
        TimelinePayload::ToolCall(ToolCallPayload {
            tool_call_id: "tool-1".into(),
            tool_name: "shell".into(),
            status: ToolCallStatus::Completed,
            summary: "Ran the build".into(),
            input_summary: None,
            output_summary: Some(output.to_string()),
            raw_extension: None,
        })
    };
    let final_message = TimelinePayload::AgentMessage(AgentMessagePayload {
        text: "Done.".into(),
        is_final: true,
    });
    let notice = TimelinePayload::SystemNotice(SystemNoticePayload {
        level: SystemNoticeLevel::Info,
        message: "Context compacted".into(),
    });
    let mut probe = |turn: Vec<(TimelineSource, TimelinePayload)>| {
        let session = AgentSession {
            id: VibexSessionId::new(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            ..session(0)
        };
        vibex_db::SessionRepository::insert(&conn, &session).unwrap();
        vibex_db::SessionRepository::update_state(&conn, &session.id, AgentSessionState::Idle)
            .unwrap();
        for (source, payload) in [(
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Build it".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        )]
        .into_iter()
        .chain(turn)
        {
            vibex_db::TimelineRepository::append(
                &mut conn,
                &session.id,
                source,
                payload,
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
        }
        // The exact read `start_auto_continue_probe` issues.
        let page = vibex_db::TimelineRepository::fetch_window(
            &conn,
            &session.id,
            None,
            None,
            AUTO_CONTINUE_PROBE_PAGE_LIMIT,
            Some(1),
            Some(AUTO_CONTINUE_PROBE_MAX_BYTES),
            TimelinePayloadDepth::Summary,
        )
        .unwrap();
        assert!(
            page.items
                .iter()
                .all(|item| item.kind != TimelineItemKind::UserMessage),
            "the oversized turn is cut below its user message"
        );
        latest_timeline_turn_ended_normally(&page.items)
    };

    assert_eq!(
        probe(vec![
            (TimelineSource::Agent, tool_call(&oversized_output)),
            (TimelineSource::Agent, final_message.clone()),
        ]),
        Some(true),
        "a final answer after an oversized tool output ended the turn"
    );
    assert_eq!(
        probe(vec![
            (TimelineSource::Agent, final_message.clone()),
            (TimelineSource::Agent, tool_call(&oversized_output)),
        ]),
        Some(false),
        "a turn that stopped on an oversized tool output did not end normally"
    );
    assert_eq!(
        probe(vec![
            (TimelineSource::Agent, tool_call(&oversized_output)),
            (TimelineSource::Agent, final_message),
            (TimelineSource::System, notice),
        ]),
        Some(true),
        "a notice after the answer does not hide the answer"
    );

    drop(conn);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

fn session_for_workspace(index: usize) -> AgentSession {
    let (project, workspace) = workspace_record(index);
    AgentSession {
        project_id: project.id,
        workspace_id: workspace.id,
        workspace_root: workspace.root_path,
        workspace_mode: workspace.mode,
        ..session(index)
    }
}

/// On a remote runtime with many workspaces, the currently selected session's
/// workspace is probed first and streams its Git availability into the UI
/// before slower background workspaces finish.
#[gpui::test]
async fn active_remote_workspace_git_entry_streams_before_background_workspaces(
    cx: &mut TestAppContext,
) {
    let Fixture {
        workbench, cx, git, ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let records = (0..6).map(workspace_record).collect::<Vec<_>>();
    let sessions = (0..6).map(session_for_workspace).collect::<Vec<_>>();
    let active_session = sessions[5].clone();
    let active_workspace_id = active_session.workspace_id.as_str().to_string();

    {
        let mut blocked = git.blocked_workspaces.lock().unwrap();
        for (_, workspace) in &records[..5] {
            blocked.insert(workspace.id.as_str().to_string());
        }
    }
    git.succeed_status
        .lock()
        .unwrap()
        .insert(active_workspace_id.clone());

    workbench.update(cx, |workbench, cx| {
        workbench.workspaces = records.clone();
        workbench.sessions = sessions.clone();
        workbench.selected_session_id = Some(active_session.id.clone());
        assert!(
            !workbench.selected_session_supports_git(),
            "before probing, the active workspace has no Git context yet"
        );
        workbench.refresh_workspace_contexts_after_overview(cx);
    });

    pump_until(cx, |cx| {
        workbench.read_with(cx, |workbench, _| workbench.selected_session_supports_git())
    });

    let still_in_flight = workbench.read_with(cx, |workbench, _| {
        workbench.remote_reads.workspace_contexts.in_flight()
    });
    assert!(
        still_in_flight,
        "the active workspace's Git entry must appear while background workspaces are still probing"
    );
    assert_eq!(
        git.reads.lock().unwrap().first().map(String::as_str),
        Some(active_workspace_id.as_str()),
        "the active workspace must be scheduled first"
    );

    git.blocked_workspaces.lock().unwrap().clear();
    git.unblock.notify_waiters();
    pump_until(cx, |cx| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.workspace_contexts.in_flight()
        })
    });
    assert_eq!(
        workbench.read_with(cx, |workbench, _| workbench.workspace_contexts.len()),
        records.len()
    );
}

/// If a newly selected workspace on a remote runtime has no context yet during
/// the 30-second remote cooldown, it is probed right away while background
/// workspaces stay throttled until the interval elapses.
#[gpui::test]
async fn missing_active_remote_workspace_bypasses_thirty_second_cooldown(cx: &mut TestAppContext) {
    let Fixture {
        workbench, cx, git, ..
    } = fixture(cx, Some(RemoteReadPacing::Direct));
    let initial = (0..2).map(workspace_record).collect::<Vec<_>>();
    let settled = |cx: &mut VisualTestContext| {
        workbench.read_with(cx, |workbench, _| {
            !workbench.remote_reads.workspace_contexts.in_flight()
        })
    };

    workbench.update(cx, |workbench, cx| {
        workbench.workspaces = initial.clone();
        workbench.sessions = (0..2).map(session_for_workspace).collect();
        workbench.refresh_workspace_contexts_after_overview(cx);
    });
    pump_until(cx, |cx| {
        settled(cx) && git.reads.lock().unwrap().len() == 3 * initial.len()
    });

    // Two new workspaces arrive immediately inside the 30s cooldown window;
    // the user selects workspace 3.
    let added_bg = workspace_record(2);
    let added_active = workspace_record(3);
    let active_session = session_for_workspace(3);
    let active_workspace_id = added_active.1.id.as_str().to_string();
    let bg_workspace_id = added_bg.1.id.as_str().to_string();
    git.succeed_status
        .lock()
        .unwrap()
        .insert(active_workspace_id.clone());

    workbench.update(cx, |workbench, cx| {
        workbench.workspaces.push(added_bg);
        workbench.workspaces.push(added_active);
        workbench.sessions.push(session_for_workspace(2));
        workbench.sessions.push(active_session.clone());
        workbench.selected_session_id = Some(active_session.id.clone());
        workbench.refresh_workspace_contexts_after_overview(cx);
    });

    pump_until(cx, |cx| {
        settled(cx)
            && workbench.read_with(cx, |workbench, _| workbench.selected_session_supports_git())
    });
    assert!(
        !workbench.read_with(cx, |workbench, _| {
            workbench.workspace_contexts.contains_key(&bg_workspace_id)
        }),
        "non-active background workspaces stay paced by the remote cooldown"
    );

    cx.executor()
        .advance_clock(remote_read_pacing::WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL);
    pump_until(cx, |cx| {
        settled(cx)
            && workbench.read_with(cx, |workbench, _| {
                workbench.workspace_contexts.contains_key(&bg_workspace_id)
            })
    });
}

/// Overview branch summaries and single-workspace `CodeWorkbench` status
/// updates both flip `selected_session_supports_git()` without waiting for a
/// full multi-workspace refresh pass.
#[gpui::test]
async fn overview_branches_and_active_git_status_enable_git_entry_immediately(
    cx: &mut TestAppContext,
) {
    let Fixture { workbench, cx, .. } = fixture(cx, Some(RemoteReadPacing::Direct));
    let records = (0..2).map(workspace_record).collect::<Vec<_>>();
    let sessions = (0..2).map(session).collect::<Vec<_>>();
    let ws0 = records[0].1.id.clone();
    let ws1 = records[1].1.id.clone();

    workbench.update(cx, |workbench, cx| {
        workbench.workspaces = records.clone();
        workbench.sessions = sessions.clone();
        workbench.selected_session_id = Some(sessions[0].id.clone());
        assert!(!workbench.selected_session_supports_git());

        let mut branches = BTreeMap::new();
        branches.insert(ws0.as_str().to_string(), "main".to_string());
        workbench.seed_workspace_contexts_from_overview_branches(&branches);
        assert!(
            workbench.selected_session_supports_git(),
            "a branch returned by list_workspaces enables the Git entry immediately"
        );

        // Workspace 1 had no branch (e.g. detached HEAD or unprobed); a live
        // single-workspace git_status observation enables it at once.
        workbench.selected_session_id = Some(sessions[1].id.clone());
        assert!(!workbench.selected_session_supports_git());
        workbench.record_active_workspace_git_status(&ws1, None, true, cx);
        assert!(workbench.selected_session_supports_git());
        assert!(
            workbench
                .workspace_contexts
                .get(ws1.as_str())
                .is_some_and(|ctx| ctx.git_available && ctx.git_dirty)
        );

        // A missing-repository error immediately disables the entry again.
        workbench.record_active_workspace_git_unavailable(&ws1, cx);
        assert!(!workbench.selected_session_supports_git());
    });
}
