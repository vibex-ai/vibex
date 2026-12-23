//! Pacing for the background reads a desktop shell issues on its own.
//!
//! A paired runtime answers every read with a fresh database connection, an
//! authentication write and two audit rows, and it cannot cancel a read the
//! client abandoned. The shell used to turn each payload-less sidebar
//! invalidation into an aborted-and-restarted overview, poll the delegated tree
//! every three seconds, probe every auto-continue session with a 500-item read
//! in parallel, and re-read every workspace's git state after each overview.
//! The state here is what keeps those reads proportional to what changed:
//!
//! - an invalidation never aborts the overview in flight; it queues at most one
//!   follow-up pass, and passes start no closer together than the link allows;
//! - the delegated tree is refreshed by the overview and by a session the
//!   workbench cannot place, with a slow fallback only while the sidebar shows;
//! - completion probes share a small permit pool and read one bounded turn;
//! - workspace contexts are re-read only for workspaces that changed;
//! - the selected session's token usage is read at most once per window, with
//!   a trailing read so the last value of a turn still lands.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::Task;
use vibex_core::{
    AgentSession, ProjectRecord, TimelineItem, TimelineItemKind, VibexSessionId, WorkspaceId,
    WorkspaceRecord,
};

/// Minimum spacing between two invalidation-driven overview passes over a
/// Direct (LAN or Tailnet) route.
pub(super) const REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT: Duration = Duration::from_secs(1);
/// Minimum spacing between two invalidation-driven overview passes while the
/// runtime is reached through the Relay, where every frame counts against the
/// room's byte budget.
pub(super) const REMOTE_OVERVIEW_MIN_INTERVAL_RELAY: Duration = Duration::from_secs(3);
/// Minimum spacing between background sidebar mirror refreshes over a Direct
/// (LAN or Tailnet) route.
pub(super) const SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT: Duration = Duration::from_secs(2);
/// Minimum spacing between background sidebar mirror refreshes while the
/// pooled runtime is reached through the Relay.
pub(super) const SIDEBAR_MIRROR_MIN_INTERVAL_RELAY: Duration = Duration::from_secs(5);
/// Minimum spacing between two delegated-tree passes against a paired runtime.
///
/// A pass is one `GetSessionTree` for the root page plus one per expanded
/// branch, so an overview that completes every second must not turn into a
/// tree walk every second.
pub(super) const DELEGATED_REMOTE_MIN_INTERVAL: Duration = Duration::from_secs(5);
/// How long a paired runtime's delegated tree may go without a pass while
/// nothing asked for one. Only spent while the sidebar is on screen.
pub(super) const DELEGATED_REMOTE_FALLBACK_INTERVAL: Duration = Duration::from_secs(120);
/// Completion probes that may be on the wire at once.
pub(super) const AUTO_CONTINUE_PROBE_CONCURRENCY: usize = 4;
/// Item ceiling of one completion probe, for a peer that ignores `max_turns`.
pub(super) const AUTO_CONTINUE_PROBE_PAGE_LIMIT: u32 = 64;
/// Byte budget of one completion probe: the newest turn, at summary depth.
pub(super) const AUTO_CONTINUE_PROBE_MAX_BYTES: u32 = 128 * 1024;
/// Workspaces whose git context is read at the same time.
pub(super) const WORKSPACE_CONTEXT_READ_CONCURRENCY: usize = 3;
/// Minimum spacing between two overview-driven workspace context refreshes
/// against a paired runtime.
pub(super) const WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL: Duration = Duration::from_secs(30);
/// Minimum spacing between two token-usage reads of the selected session on a
/// paired runtime.
pub(super) const REMOTE_TOKEN_USAGE_MIN_INTERVAL: Duration = Duration::from_secs(2);
/// Byte budget of one page the session search index reads.
pub(super) const SESSION_SEARCH_INDEX_PAGE_MAX_BYTES: u32 = 1024 * 1024;

/// Whether a session lives inside a Bot home workspace.
///
/// The remote `ListWorkspaces` handler intentionally omits Bot home workspaces,
/// so delta overview passes must not treat a Bot home session's `workspace_id`
/// as an unknown workspace that forces a full `list_workspaces` re-read.
pub(super) fn session_uses_bot_home_workspace(
    session: &AgentSession,
    bot_home_workspace_ids: &HashSet<WorkspaceId>,
) -> bool {
    bot_home_workspace_ids.contains(&session.workspace_id)
        || vibex_core::is_bot_home_root_path(&session.workspace_root, None)
}

/// How the shell reaches the runtime it drives, which sets how close together
/// its background passes may run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemoteReadPacing {
    Direct,
    Relay,
}

impl RemoteReadPacing {
    pub(super) fn for_route(is_relay_route: bool) -> Self {
        if is_relay_route {
            Self::Relay
        } else {
            Self::Direct
        }
    }

    pub(super) fn overview_min_interval(self) -> Duration {
        match self {
            Self::Direct => REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT,
            Self::Relay => REMOTE_OVERVIEW_MIN_INTERVAL_RELAY,
        }
    }

    pub(super) fn sidebar_mirror_min_interval(self) -> Duration {
        match self {
            Self::Direct => SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT,
            Self::Relay => SIDEBAR_MIRROR_MIN_INTERVAL_RELAY,
        }
    }
}

/// The route a paired runtime is reached over, read when a pass is scheduled.
///
/// A pairing with both Direct and Relay candidates is not relay-only, yet its
/// transport fails over to the Relay whenever the Direct candidates are out of
/// reach, and back again. The pacing therefore follows the transport's active
/// route at each scheduling decision instead of the credential it was paired
/// with.
#[derive(Clone)]
pub(super) struct RemoteRoute {
    is_relay_route: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl RemoteRoute {
    pub(super) fn new(is_relay_route: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            is_relay_route: Arc::new(is_relay_route),
        }
    }

    /// A route that never changes, for tests that do not exercise failover.
    #[cfg(test)]
    pub(super) fn fixed(pacing: RemoteReadPacing) -> Self {
        let is_relay_route = pacing == RemoteReadPacing::Relay;
        Self::new(move || is_relay_route)
    }

    pub(super) fn pacing(&self) -> RemoteReadPacing {
        RemoteReadPacing::for_route((self.is_relay_route)())
    }
}

impl fmt::Debug for RemoteRoute {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("RemoteRoute")
            .field(&self.pacing())
            .finish()
    }
}

/// Why an overview pass is asked for without a local mutation behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentOverviewTrigger {
    /// The authority invalidated the sidebar, or the ownership tree found a
    /// root the list does not have. Session rows changed; the Agent and
    /// Profile catalogue did not.
    Invalidated,
    /// The transport reconnected. Anything may have changed while it was
    /// down, so the pass re-reads the catalogue too.
    Reconnected,
}

impl AgentOverviewTrigger {
    pub(super) fn needs_agent_catalog(self) -> bool {
        matches!(self, Self::Reconnected)
    }
}

/// What an invalidation-driven overview request should do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OverviewRequest {
    /// Nothing is in flight and the minimum interval has passed.
    StartNow,
    /// Nothing is in flight; start once this much more time has passed.
    Wait(Duration),
    /// A pass is in flight or a follow-up is already scheduled; the request is
    /// folded into that follow-up.
    Queued,
}

/// Single-flight bookkeeping for the overview pass.
///
/// At most one pass is in flight and at most one follow-up is queued behind
/// it, however many invalidations arrive meanwhile: N invalidations during a
/// pass cost one more pass, not N restarts.
#[derive(Debug, Default)]
pub(super) struct OverviewCoalescer {
    in_flight: bool,
    rerun_pending: bool,
    last_started_at: Option<Instant>,
}

impl OverviewCoalescer {
    pub(super) fn request(&mut self, now: Instant, min_interval: Duration) -> OverviewRequest {
        if self.in_flight || self.rerun_pending {
            self.rerun_pending = true;
            return OverviewRequest::Queued;
        }
        let wait = self.remaining(now, min_interval);
        if wait.is_zero() {
            OverviewRequest::StartNow
        } else {
            self.rerun_pending = true;
            OverviewRequest::Wait(wait)
        }
    }

    /// A pass started. It reads everything an earlier request asked about, so
    /// a queued follow-up is folded into it.
    pub(super) fn started(&mut self, now: Instant) {
        self.in_flight = true;
        self.rerun_pending = false;
        self.last_started_at = Some(now);
    }

    /// The pass in flight settled. Returns how long the queued follow-up has
    /// to wait, when one is queued.
    pub(super) fn finished(&mut self, now: Instant, min_interval: Duration) -> Option<Duration> {
        self.in_flight = false;
        self.rerun_pending
            .then(|| self.remaining(now, min_interval))
    }

    /// Claims the queued follow-up once its wait is over.
    pub(super) fn take_followup(&mut self) -> bool {
        !self.in_flight && std::mem::take(&mut self.rerun_pending)
    }

    #[cfg(test)]
    pub(super) fn in_flight(&self) -> bool {
        self.in_flight
    }

    fn remaining(&self, now: Instant, min_interval: Duration) -> Duration {
        self.last_started_at.map_or(Duration::ZERO, |started| {
            min_interval.saturating_sub(now.saturating_duration_since(started))
        })
    }
}

/// Which background mirror projections are due to refresh now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SidebarMirrorRefreshDue {
    pub(super) sidebar: bool,
    pub(super) bots: bool,
}

impl SidebarMirrorRefreshDue {
    pub(super) fn any(self) -> bool {
        self.sidebar || self.bots
    }
}

/// Coalescing pacer for a pooled remote runtime's L1 sidebar and Bot mirror pump.
///
/// Bursty events arriving within `min_interval` collapse into a single trailing
/// refresh instead of running back-to-back mirror passes, while events after a
/// quiet period fire on the leading edge.
#[derive(Debug)]
pub(super) struct SidebarMirrorPacer {
    last_sidebar_refresh: Instant,
    last_bot_refresh: Instant,
    pending_sidebar: bool,
    pending_bots: bool,
}

impl SidebarMirrorPacer {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_sidebar_refresh: now,
            last_bot_refresh: now,
            pending_sidebar: false,
            pending_bots: false,
        }
    }

    pub(super) fn request_sidebar(&mut self) {
        self.pending_sidebar = true;
    }

    pub(super) fn request_bots(&mut self) {
        self.pending_bots = true;
    }

    pub(super) fn request_both(&mut self) {
        self.pending_sidebar = true;
        self.pending_bots = true;
    }

    pub(super) fn record_sidebar_completed(&mut self, now: Instant) {
        self.last_sidebar_refresh = now;
        self.pending_sidebar = false;
    }

    pub(super) fn record_bots_completed(&mut self, now: Instant) {
        self.last_bot_refresh = now;
        self.pending_bots = false;
    }

    /// Returns the next instant when at least one pending refresh becomes due.
    pub(super) fn next_deadline(&self, min_interval: Duration) -> Option<Instant> {
        let sidebar_at = self
            .pending_sidebar
            .then(|| self.last_sidebar_refresh + min_interval);
        let bots_at = self
            .pending_bots
            .then(|| self.last_bot_refresh + min_interval);
        match (sidebar_at, bots_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Claims whichever pending refreshes have satisfied `min_interval` by `now`.
    pub(super) fn take_due(
        &mut self,
        now: Instant,
        min_interval: Duration,
    ) -> SidebarMirrorRefreshDue {
        let sidebar = self.pending_sidebar
            && now.saturating_duration_since(self.last_sidebar_refresh) >= min_interval;
        let bots = self.pending_bots
            && now.saturating_duration_since(self.last_bot_refresh) >= min_interval;
        if sidebar {
            self.pending_sidebar = false;
        }
        if bots {
            self.pending_bots = false;
        }
        SidebarMirrorRefreshDue { sidebar, bots }
    }
}

/// What a workspace looked like when its git context was last read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkspaceContextMark {
    project: ProjectRecord,
    workspace: WorkspaceRecord,
    /// The newest `updated_at_ms` among the workspace's sessions at the time,
    /// in the authority's clock, so no client clock is compared against it.
    newest_session_update_ms: i64,
}

/// Which workspace contexts are out of date with the overview.
#[derive(Debug, Default)]
pub(super) struct WorkspaceContextFreshness {
    marks: BTreeMap<String, WorkspaceContextMark>,
    last_refresh_at: Option<Instant>,
    in_flight: bool,
    pending: bool,
    /// The refresh in flight was issued before the last [`Self::invalidate_all`],
    /// so what it read may predate the change and must not be recorded.
    invalidated_in_flight: bool,
}

impl WorkspaceContextFreshness {
    /// The workspaces whose context an overview made stale: new or changed
    /// records, records without a context, and workspaces a session has been
    /// active in since their context was read.
    pub(super) fn stale_workspace_ids(
        &self,
        workspaces: &[(ProjectRecord, WorkspaceRecord)],
        newest: &BTreeMap<String, i64>,
        has_context: impl Fn(&str) -> bool,
    ) -> BTreeSet<String> {
        workspaces
            .iter()
            .filter(|(project, workspace)| {
                let id = workspace.id.as_str();
                let Some(mark) = self.marks.get(id) else {
                    return true;
                };
                !has_context(id)
                    || mark.project != *project
                    || mark.workspace != *workspace
                    || newest
                        .get(id)
                        .is_some_and(|newest| *newest > mark.newest_session_update_ms)
            })
            .map(|(_, workspace)| workspace.id.as_str().to_string())
            .collect()
    }

    /// How long an overview-driven refresh still has to wait.
    pub(super) fn wait(&self, now: Instant) -> Duration {
        self.last_refresh_at.map_or(Duration::ZERO, |refreshed| {
            WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL
                .saturating_sub(now.saturating_duration_since(refreshed))
        })
    }

    pub(super) fn started(&mut self, now: Instant) {
        self.in_flight = true;
        self.pending = false;
        self.invalidated_in_flight = false;
        self.last_refresh_at = Some(now);
    }

    pub(super) fn finished(&mut self) {
        self.in_flight = false;
    }

    pub(super) fn in_flight(&self) -> bool {
        self.in_flight
    }

    pub(super) fn mark_pending(&mut self) {
        self.pending = true;
    }

    pub(super) fn take_pending(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }

    /// Forgets every recorded read, so the next check finds each workspace
    /// stale.
    ///
    /// A git change the authority announces without a session behind it — a
    /// commit, checkout or stage from another client — names no workspace and
    /// moves no session timestamp, so nothing else would mark it.
    pub(super) fn invalidate_all(&mut self) {
        self.marks.clear();
        self.invalidated_in_flight = self.in_flight;
    }

    /// Records the contexts a refresh read, against the session activity the
    /// shell had seen when the refresh was issued.
    pub(super) fn record(
        &mut self,
        refreshed: &[(ProjectRecord, WorkspaceRecord)],
        newest: &BTreeMap<String, i64>,
    ) {
        if self.invalidated_in_flight {
            return;
        }
        for (project, workspace) in refreshed {
            let id = workspace.id.as_str().to_string();
            let newest_session_update_ms = newest.get(id.as_str()).copied().unwrap_or(i64::MIN);
            self.marks.insert(
                id,
                WorkspaceContextMark {
                    project: project.clone(),
                    workspace: workspace.clone(),
                    newest_session_update_ms,
                },
            );
        }
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.marks.retain(|id, _| keep(id));
    }
}

/// The newest `updated_at_ms` of the sessions in each workspace.
pub(super) fn newest_session_update_by_workspace<'a>(
    sessions: impl IntoIterator<Item = &'a AgentSession>,
) -> BTreeMap<String, i64> {
    let mut newest = BTreeMap::new();
    for session in sessions {
        newest
            .entry(session.workspace_id.as_str().to_string())
            .and_modify(|value: &mut i64| *value = (*value).max(session.updated_at_ms))
            .or_insert(session.updated_at_ms);
    }
    newest
}

/// Background-read state scoped to the authority the shell drives.
pub(super) struct RemoteReadState {
    /// `Some` while a paired runtime is installed; `None` for the embedded one.
    pub(super) route: Option<RemoteRoute>,
    pub(super) overview: OverviewCoalescer,
    pub(super) overview_followup_task: Option<Task<()>>,
    /// Set by the coalesced path right before it starts a pass that may skip
    /// the Agent and Profile catalogue; consumed by the pass itself.
    pub(super) overview_light_next: bool,
    /// Set by the coalesced path right before it starts a pass: an
    /// invalidation may be answered by a catalogue delta, while a direct pass
    /// follows this shell's own mutation and reads the catalogue whole.
    pub(super) overview_delta_next: bool,
    /// A queued follow-up must re-read the catalogue (a reconnect asked).
    pub(super) overview_needs_catalog: bool,
    /// A full pass has installed the catalogue for this authority.
    pub(super) overview_catalog_loaded: bool,
    pub(super) delegated_last_pass_at: Option<Instant>,
    /// Shared by every completion probe; a probe holds one permit while its
    /// read is on the wire and releases it when the read ends or is dropped.
    pub(super) probe_permits: Arc<tokio::sync::Semaphore>,
    pub(super) workspace_contexts: WorkspaceContextFreshness,
    pub(super) workspace_context_trailing_task: Option<Task<()>>,
    pub(super) token_usage_last_read: Option<(VibexSessionId, Instant)>,
    pub(super) token_usage_trailing_task: Option<Task<()>>,
}

impl Default for RemoteReadState {
    fn default() -> Self {
        Self {
            route: None,
            overview: OverviewCoalescer::default(),
            overview_followup_task: None,
            overview_light_next: false,
            overview_delta_next: false,
            overview_needs_catalog: false,
            overview_catalog_loaded: false,
            delegated_last_pass_at: None,
            probe_permits: Arc::new(tokio::sync::Semaphore::new(AUTO_CONTINUE_PROBE_CONCURRENCY)),
            workspace_contexts: WorkspaceContextFreshness::default(),
            workspace_context_trailing_task: None,
            token_usage_last_read: None,
            token_usage_trailing_task: None,
        }
    }
}

impl RemoteReadState {
    /// Forgets everything learned about the authority being left. The route
    /// is owned by the remote client install and survives.
    pub(super) fn reset_authority(&mut self) {
        let route = self.route.take();
        let probe_permits = self.probe_permits.clone();
        *self = Self {
            route,
            probe_permits,
            ..Self::default()
        };
    }

    /// The pacing of the route the paired runtime is reached over right now.
    pub(super) fn pacing(&self) -> Option<RemoteReadPacing> {
        self.route.as_ref().map(RemoteRoute::pacing)
    }

    pub(super) fn overview_min_interval(&self) -> Duration {
        self.pacing()
            .map_or(Duration::ZERO, RemoteReadPacing::overview_min_interval)
    }

    /// How long the token-usage read for `session_id` still has to wait.
    pub(super) fn token_usage_wait(&self, session_id: &VibexSessionId, now: Instant) -> Duration {
        if self.route.is_none() {
            return Duration::ZERO;
        }
        self.token_usage_last_read
            .as_ref()
            .filter(|(last, _)| last == session_id)
            .map_or(Duration::ZERO, |(_, read_at)| {
                REMOTE_TOKEN_USAGE_MIN_INTERVAL
                    .saturating_sub(now.saturating_duration_since(*read_at))
            })
    }

    /// How long a delegated-tree pass still has to wait.
    pub(super) fn delegated_pass_wait(&self, now: Instant) -> Duration {
        if self.route.is_none() {
            return Duration::ZERO;
        }
        self.delegated_last_pass_at.map_or(Duration::ZERO, |last| {
            DELEGATED_REMOTE_MIN_INTERVAL.saturating_sub(now.saturating_duration_since(last))
        })
    }
}

/// Where a delta read of an indexed session resumes: the newest user message.
///
/// A user message always opens a conversational turn, so every search
/// document below it belongs to a turn that can no longer change, while the
/// turn it opens may still be growing and is re-read whole.
pub(super) fn session_search_resume_sequence(items: &[TimelineItem]) -> Option<i64> {
    items
        .iter()
        .rev()
        .find(|item| item.kind == TimelineItemKind::UserMessage)
        .map(|item| item.sequence)
}

/// Whether a delta read really starts at the turn the index resumes from.
///
/// A history rewritten below the resume point (an edited message, a
/// compaction) no longer holds that user message where the index left it, and
/// only a full read can describe it again.
pub(super) fn session_search_delta_is_contiguous(items: &[TimelineItem], resume_from: i64) -> bool {
    items.first().is_some_and(|item| {
        item.sequence == resume_from && item.kind == TimelineItemKind::UserMessage
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn invalidations_during_a_pass_queue_exactly_one_follow_up() {
        let base = Instant::now();
        let mut coalescer = OverviewCoalescer::default();
        let min = Duration::from_secs(1);
        assert_eq!(coalescer.request(base, min), OverviewRequest::StartNow);
        coalescer.started(base);
        for offset in 1..=50 {
            assert_eq!(
                coalescer.request(at(base, offset * 10), min),
                OverviewRequest::Queued,
                "an invalidation never aborts the pass in flight"
            );
        }
        // The pass took 600 ms, so its follow-up waits out the rest of the
        // minimum interval.
        assert_eq!(
            coalescer.finished(at(base, 600), min),
            Some(Duration::from_millis(400))
        );
        assert!(coalescer.take_followup());
        assert!(!coalescer.take_followup(), "one follow-up, not fifty");
        coalescer.started(at(base, 1_000));
        assert_eq!(coalescer.finished(at(base, 1_500), min), None);
    }

    #[test]
    fn a_quiet_coalescer_starts_at_once_and_then_paces() {
        let base = Instant::now();
        let mut coalescer = OverviewCoalescer::default();
        let min = Duration::from_secs(3);
        coalescer.started(base);
        assert_eq!(coalescer.finished(at(base, 200), min), None);
        assert_eq!(
            coalescer.request(at(base, 1_000), min),
            OverviewRequest::Wait(Duration::from_secs(2))
        );
        assert_eq!(
            coalescer.request(at(base, 1_500), min),
            OverviewRequest::Queued
        );
        assert!(coalescer.take_followup());
        coalescer.started(at(base, 3_000));
        assert!(coalescer.in_flight());
        assert_eq!(coalescer.finished(at(base, 3_100), min), None);
        assert_eq!(
            coalescer.request(at(base, 9_000), min),
            OverviewRequest::StartNow
        );
    }

    #[test]
    fn an_explicit_pass_absorbs_a_queued_follow_up() {
        let base = Instant::now();
        let mut coalescer = OverviewCoalescer::default();
        let min = Duration::from_secs(1);
        coalescer.started(base);
        assert_eq!(coalescer.request(base, min), OverviewRequest::Queued);
        // A mutation restarted the overview; it reads what the queued request
        // asked about.
        coalescer.started(at(base, 10));
        assert_eq!(coalescer.finished(at(base, 300), min), None);
        assert!(!coalescer.take_followup());
    }

    fn record(id: &str, updated_at_ms: i64) -> (ProjectRecord, WorkspaceRecord) {
        let project_id = vibex_core::ProjectId::parse(format!("project_{id}")).unwrap();
        (
            ProjectRecord {
                id: project_id.clone(),
                name: id.into(),
                root_path: format!("/{id}"),
                created_at_ms: 1,
                updated_at_ms,
                moved: None,
            },
            WorkspaceRecord {
                id: vibex_core::WorkspaceId::parse(format!("workspace_{id}")).unwrap(),
                project_id,
                root_path: format!("/{id}"),
                mode: vibex_core::WorkspaceMode::CurrentCheckout,
                created_at_ms: 1,
                updated_at_ms,
            },
        )
    }

    fn session_in(workspace: &WorkspaceRecord, updated_at_ms: i64) -> AgentSession {
        AgentSession {
            id: VibexSessionId::parse(format!("session_{}_{updated_at_ms}", workspace.id)).unwrap(),
            title: "Session".into(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: 1,
            updated_at_ms,
            last_message_at_ms: updated_at_ms,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        }
    }

    #[test]
    fn only_changed_workspaces_are_stale() {
        let mut freshness = WorkspaceContextFreshness::default();
        let workspaces = vec![record("a", 1), record("b", 1), record("c", 1)];
        let sessions = vec![
            session_in(&workspaces[0].1, 10),
            session_in(&workspaces[1].1, 10),
        ];
        let newest = newest_session_update_by_workspace(&sessions);
        let all = freshness.stale_workspace_ids(&workspaces, &newest, |_| false);
        assert_eq!(all.len(), 3, "nothing has been read yet");
        freshness.record(&workspaces, &newest);
        assert!(
            freshness
                .stale_workspace_ids(&workspaces, &newest, |_| true)
                .is_empty(),
            "an overview that changed nothing re-reads nothing"
        );

        // A session worked in `a`, `b`'s record changed, and `c` lost its
        // context.
        let mut changed = workspaces.clone();
        changed[1] = record("b", 2);
        let sessions = vec![
            session_in(&workspaces[0].1, 20),
            session_in(&workspaces[1].1, 10),
        ];
        let newest = newest_session_update_by_workspace(&sessions);
        let stale = freshness.stale_workspace_ids(&changed, &newest, |id| id != "workspace_c");
        assert_eq!(
            stale.into_iter().collect::<Vec<_>>(),
            vec!["workspace_a", "workspace_b", "workspace_c"]
        );
        freshness.record(&changed, &newest);
        assert!(
            freshness
                .stale_workspace_ids(&changed, &newest, |_| true)
                .is_empty()
        );
    }

    #[test]
    fn workspace_context_refreshes_are_throttled() {
        let base = Instant::now();
        let mut freshness = WorkspaceContextFreshness::default();
        assert_eq!(freshness.wait(base), Duration::ZERO);
        freshness.started(base);
        assert!(freshness.in_flight());
        freshness.finished();
        assert_eq!(
            freshness.wait(at(base, 10_000)),
            WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL - Duration::from_secs(10)
        );
        assert_eq!(
            freshness.wait(base + WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL),
            Duration::ZERO
        );
    }

    #[test]
    fn remote_token_usage_and_tree_passes_are_paced_only_for_a_paired_runtime() {
        let base = Instant::now();
        let session = VibexSessionId::parse("session_paced").unwrap();
        let mut state = RemoteReadState {
            token_usage_last_read: Some((session.clone(), base)),
            delegated_last_pass_at: Some(base),
            ..RemoteReadState::default()
        };
        assert_eq!(
            state.token_usage_wait(&session, at(base, 500)),
            Duration::ZERO
        );
        assert_eq!(state.delegated_pass_wait(at(base, 500)), Duration::ZERO);
        state.route = Some(RemoteRoute::fixed(RemoteReadPacing::Direct));
        assert_eq!(
            state.token_usage_wait(&session, at(base, 500)),
            Duration::from_millis(1_500)
        );
        assert_eq!(
            state.token_usage_wait(&VibexSessionId::parse("session_other").unwrap(), base),
            Duration::ZERO,
            "another session's read is not throttled by this one"
        );
        assert_eq!(
            state.delegated_pass_wait(at(base, 1_000)),
            DELEGATED_REMOTE_MIN_INTERVAL - Duration::from_secs(1)
        );
        state.reset_authority();
        assert_eq!(state.pacing(), Some(RemoteReadPacing::Direct));
        assert!(state.token_usage_last_read.is_none());
        assert_eq!(
            state.overview_min_interval(),
            REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT
        );
        state.route = Some(RemoteRoute::fixed(RemoteReadPacing::Relay));
        assert_eq!(
            state.overview_min_interval(),
            REMOTE_OVERVIEW_MIN_INTERVAL_RELAY
        );
    }

    /// A Direct+Relay pairing is not relay-only, but its transport fails over
    /// to the Relay off-network. The pacing follows the active route.
    #[test]
    fn overview_pacing_follows_the_active_route() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let relay = Arc::new(AtomicBool::new(false));
        let probe = relay.clone();
        let mut state = RemoteReadState {
            route: Some(RemoteRoute::new(move || probe.load(Ordering::SeqCst))),
            ..RemoteReadState::default()
        };
        assert_eq!(state.pacing(), Some(RemoteReadPacing::Direct));
        assert_eq!(
            state.overview_min_interval(),
            REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT
        );
        relay.store(true, Ordering::SeqCst);
        assert_eq!(state.pacing(), Some(RemoteReadPacing::Relay));
        assert_eq!(
            state.overview_min_interval(),
            REMOTE_OVERVIEW_MIN_INTERVAL_RELAY
        );
        state.reset_authority();
        assert_eq!(
            state.pacing(),
            Some(RemoteReadPacing::Relay),
            "switching authority keeps the installed route"
        );
        relay.store(false, Ordering::SeqCst);
        assert_eq!(
            state.overview_min_interval(),
            REMOTE_OVERVIEW_MIN_INTERVAL_DIRECT,
            "and the route recovering to Direct speeds passes back up"
        );
    }

    #[test]
    fn a_git_invalidation_makes_every_workspace_stale() {
        let mut freshness = WorkspaceContextFreshness::default();
        let workspaces = vec![record("a", 1), record("b", 1)];
        let newest = newest_session_update_by_workspace(std::iter::empty());
        freshness.record(&workspaces, &newest);
        assert!(
            freshness
                .stale_workspace_ids(&workspaces, &newest, |_| true)
                .is_empty(),
            "no record and no session moved"
        );
        freshness.invalidate_all();
        assert_eq!(
            freshness
                .stale_workspace_ids(&workspaces, &newest, |_| true)
                .len(),
            2
        );

        // A refresh that was already on the wire may have read the state from
        // before the change, so what it read does not count as fresh.
        let base = Instant::now();
        freshness.started(base);
        freshness.invalidate_all();
        freshness.finished();
        freshness.record(&workspaces, &newest);
        assert_eq!(
            freshness
                .stale_workspace_ids(&workspaces, &newest, |_| true)
                .len(),
            2
        );
        freshness.started(base);
        freshness.finished();
        freshness.record(&workspaces, &newest);
        assert!(
            freshness
                .stale_workspace_ids(&workspaces, &newest, |_| true)
                .is_empty(),
            "the next refresh records again"
        );
    }

    #[test]
    fn the_delegated_fallback_is_slow() {
        assert!(DELEGATED_REMOTE_FALLBACK_INTERVAL >= Duration::from_secs(60));
        const {
            assert!(AUTO_CONTINUE_PROBE_CONCURRENCY <= 4);
            assert!(AUTO_CONTINUE_PROBE_PAGE_LIMIT < 500);
        }
    }

    #[test]
    fn session_uses_bot_home_workspace_matches_known_ids_and_standard_paths() {
        let (_, ws_project) = record("project", 1);
        let (_, mut ws_bot_standard) = record("bot_std", 1);
        ws_bot_standard.root_path = "/home/user/.vibex/bots/assistant/home".to_owned();
        let (_, mut ws_bot_custom) = record("bot_custom", 1);
        ws_bot_custom.root_path = "/srv/custom-bot-home".to_owned();

        let mut known_bot_home_ids = HashSet::new();
        known_bot_home_ids.insert(ws_bot_custom.id.clone());

        assert!(!session_uses_bot_home_workspace(
            &session_in(&ws_project, 1),
            &known_bot_home_ids
        ));
        assert!(
            session_uses_bot_home_workspace(&session_in(&ws_bot_standard, 1), &HashSet::new()),
            "standard Bot home path should match even before Bot statuses populate known ids"
        );
        assert!(session_uses_bot_home_workspace(
            &session_in(&ws_bot_custom, 1),
            &known_bot_home_ids
        ));
    }

    #[test]
    fn sidebar_mirror_pacer_coalesces_bursts_and_paces_by_route() {
        assert_eq!(
            RemoteReadPacing::Direct.sidebar_mirror_min_interval(),
            SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT
        );
        assert_eq!(
            RemoteReadPacing::Relay.sidebar_mirror_min_interval(),
            SIDEBAR_MIRROR_MIN_INTERVAL_RELAY
        );
        assert!(SIDEBAR_MIRROR_MIN_INTERVAL_RELAY > SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT);

        let base = Instant::now();
        let mut pacer = SidebarMirrorPacer::new(base);
        assert_eq!(
            pacer.next_deadline(SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT),
            None
        );

        // Multiple sidebar invalidations within the window collapse into one trailing refresh.
        pacer.request_sidebar();
        pacer.request_sidebar();
        assert_eq!(
            pacer.take_due(at(base, 500), SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT),
            SidebarMirrorRefreshDue::default()
        );
        assert_eq!(
            pacer.next_deadline(SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT),
            Some(base + SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT)
        );
        // Switching to Relay widens the deadline without losing the pending flag.
        assert_eq!(
            pacer.next_deadline(SIDEBAR_MIRROR_MIN_INTERVAL_RELAY),
            Some(base + SIDEBAR_MIRROR_MIN_INTERVAL_RELAY)
        );
        assert_eq!(
            pacer.take_due(
                base + SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT,
                SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT,
            ),
            SidebarMirrorRefreshDue {
                sidebar: true,
                bots: false,
            }
        );
        pacer.record_sidebar_completed(base + SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT);
        assert_eq!(
            pacer.next_deadline(SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT),
            None
        );

        // A Bot event arriving after a quiet period fires immediately on the leading edge.
        let later = base + Duration::from_secs(10);
        pacer.request_bots();
        assert_eq!(
            pacer.take_due(later, SIDEBAR_MIRROR_MIN_INTERVAL_RELAY),
            SidebarMirrorRefreshDue {
                sidebar: false,
                bots: true,
            }
        );
        pacer.record_bots_completed(later);

        // Requesting both tracks independent timers cleanly.
        pacer.request_both();
        assert_eq!(
            pacer.take_due(later, SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT),
            SidebarMirrorRefreshDue {
                sidebar: true,
                bots: false,
            }
        );
        pacer.record_sidebar_completed(later);
        assert_eq!(
            pacer.next_deadline(SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT),
            Some(later + SIDEBAR_MIRROR_MIN_INTERVAL_DIRECT)
        );
    }
}
