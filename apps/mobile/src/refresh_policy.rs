//! Pacing for the phone's remote reads (#61, phase 1a).
//!
//! The desktop runtime publishes a payload-less `sidebar` invalidation on every
//! session update, up to four times a second while an agent works, and every
//! reconnect earns one `ResyncRequired` per topic. Answering each of those with
//! a full catalog read kept the phone re-reading back to back. The types here
//! decide *when* a read runs; `SessionService` decides *what* it reads.
//!
//! Everything in this module is plain state driven by an explicit `Instant`, so
//! the policy is tested without timers, sockets, or a UI runtime.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use vibex_backend::{BackendError, BackendEventStream, BackendProjection, BackendRefetch};

/// Quiet period after the last invalidation before the catalog is read again.
pub(crate) const SIDEBAR_REFRESH_DEBOUNCE: Duration = Duration::from_millis(750);

/// Longest an invalidation waits while more keep arriving. Without it a
/// runtime that invalidates every 250 ms would starve the trailing edge.
pub(crate) const SIDEBAR_REFRESH_MAX_WAIT: Duration = Duration::from_secs(3);

/// Minimum spacing between the starts of two invalidation-driven passes while
/// the app is in the foreground.
pub(crate) const REFRESH_MIN_INTERVAL: Duration = Duration::from_secs(3);

/// Minimum spacing between invalidation-driven passes while backgrounded.
pub(crate) const REFRESH_BACKGROUND_MIN_INTERVAL: Duration = Duration::from_secs(30);

/// Minimum gap between the end of one pass and the start of the next, so a
/// slow pass is never followed by an immediate second full read.
pub(crate) const REFRESH_MIN_GAP_AFTER_PASS: Duration = Duration::from_secs(1);

/// Coalescing window for refreshes the user is waiting on (resume, a mutation
/// they just made). Short enough to feel immediate, long enough to merge the
/// triggers that fire together.
pub(crate) const PROMPT_REFRESH_DELAY: Duration = Duration::from_millis(200);

/// First wait after a catalog read failed with a back-off signal, and its cap.
pub(crate) const REFRESH_RETRY_BASE: Duration = Duration::from_secs(2);
pub(crate) const REFRESH_RETRY_CAP: Duration = Duration::from_secs(60);

/// First wait after the Relay or gateway rate-limited the phone, and its cap.
pub(crate) const RATE_LIMIT_RETRY_BASE: Duration = Duration::from_secs(30);
pub(crate) const RATE_LIMIT_RETRY_CAP: Duration = Duration::from_secs(600);

/// Automatic retries after consecutive transient failures. Past this the phone
/// stops retrying on its own and waits for the next invalidation or resume
/// (still paced by the capped backoff).
pub(crate) const REFRESH_MAX_AUTO_RETRIES: u32 = 5;

/// Resume, screen-on, and user-present wakes inside this window are one wake.
pub(crate) const RESUME_DEDUP_WINDOW: Duration = Duration::from_secs(5);

/// A resume skips the catalog read when the socket never dropped and the last
/// successful read is younger than this.
pub(crate) const RESUME_CATALOG_FRESH_FOR: Duration = Duration::from_secs(30);

/// Lag notices that arrive within this window are answered by one refetch.
pub(crate) const LAG_BATCH_WINDOW: Duration = Duration::from_millis(150);

/// Distinct sessions a lag batch remembers by name. Past this the batch is
/// treated as if a lag named no session (the open transcript is re-read).
pub(crate) const LAG_MAX_NAMED_SESSIONS: usize = 16;

/// First wait before re-sending a live-scope update that failed.
pub(crate) const LIVE_SCOPE_RETRY_BASE: Duration = Duration::from_secs(1);

/// Longest wait between live-scope update attempts.
pub(crate) const LIVE_SCOPE_RETRY_CAP: Duration = Duration::from_secs(300);

/// Retries the update task makes on its own before it leaves the scope to the
/// next heartbeat (which keeps retrying on the same, growing schedule).
pub(crate) const LIVE_SCOPE_MAX_INLINE_RETRIES: u32 = 4;

/// Every topic the phone listens to in the foreground.
pub(crate) const FOREGROUND_TOPICS: &[&str] = &[
    "agent_session",
    "agent_notification",
    "sidebar",
    "terminal",
    "file",
    "git",
    "provider",
    "device",
    "runtime",
    "scheduled",
    "automation",
];

/// Topics kept while backgrounded: notifications, the catalog, and
/// management. Runtime, Terminal, Files, and Git only feed visible panels.
pub(crate) const BACKGROUND_TOPICS: &[&str] = &[
    "agent_session",
    "agent_notification",
    "sidebar",
    "provider",
    "device",
    "scheduled",
    "automation",
];

/// How soon a requested catalog read should run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefreshUrgency {
    /// A payload-less invalidation or a lag: debounced and paced.
    Invalidation,
    /// Something the user is waiting on: only coalesced, never paced.
    Prompt,
}

/// What a back-off-worthy failure says about the far side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackoffSignal {
    /// Request timeout or the gateway's per-connection slot limit: the socket
    /// is fine, the runtime is busy.
    Transient,
    /// The Relay or gateway is rate-limiting this phone. Retrying only makes
    /// the limit (or a ban) last longer.
    RateLimited,
}

/// Classifies a catalog read failure as a back-off signal, if it is one.
pub(crate) fn backoff_signal(error: &BackendError) -> Option<BackoffSignal> {
    match error.code.as_str() {
        "remote_rpc_timeout" | "remote_rpc_concurrency_limit" => Some(BackoffSignal::Transient),
        "remote_rate_limited"
        | "relay_rate_limit"
        | "relay_bandwidth_limit"
        | "relay_queue_limit"
        | "relay_connection_limit"
        | "relay_traffic_limit_exceeded"
        | vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE
        | vibex_core::RELAY_NETWORK_BLOCKED_CODE
        | vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE => Some(BackoffSignal::RateLimited),
        _ => None,
    }
}

/// How long a refusal says nothing can succeed, past the usual backoff. A
/// used-up Relay daily allowance resets at 00:00 UTC, and every early retry
/// against it counts towards an address ban; `now_unix_ms` is wall-clock time.
pub(crate) fn refusal_floor(error: &BackendError, now_unix_ms: i64) -> Option<Duration> {
    (error.code == vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE)
        .then(|| until_next_utc_day(now_unix_ms))
}

/// How `connection_loop` should wait after a connect or initial-listing error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReconnectDirective {
    /// Fatal traffic limit: stay offline until the user explicitly retries.
    ManualOnly,
    /// Hold reconnects for at least this long (manual retry / network change
    /// still wakes early).
    Wait(Duration),
    /// Use the normal short exponential reconnect backoff.
    Default,
}

/// Decides how long `connection_loop` should hold off after a connect or
/// initial-listing failure so Relay bans and spent daily allowances do not
/// reconnect-storm every 15 s and trigger repeated address bans.
pub(crate) fn reconnect_directive(
    error: &BackendError,
    refusal_strikes: &mut u32,
    now_unix_ms: i64,
) -> ReconnectDirective {
    if error.code == vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE
        || error.code == vibex_core::RelayErrorCode::TrafficLimitExceeded.as_str()
    {
        return ReconnectDirective::ManualOnly;
    }
    if let Some(floor) = refusal_floor(error, now_unix_ms) {
        *refusal_strikes = refusal_strikes.saturating_add(1);
        return ReconnectDirective::Wait(floor.max(RATE_LIMIT_RETRY_BASE));
    }
    if backoff_signal(error) == Some(BackoffSignal::RateLimited) {
        *refusal_strikes = refusal_strikes.saturating_add(1);
        return ReconnectDirective::Wait(RetryBackoff::base_delay(
            BackoffSignal::RateLimited,
            *refusal_strikes,
        ));
    }
    *refusal_strikes = 0;
    ReconnectDirective::Default
}

/// Time until the next 00:00 UTC, when the Relay resets daily allowances.
pub(crate) fn until_next_utc_day(now_unix_ms: i64) -> Duration {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let remaining = DAY_MS - now_unix_ms.rem_euclid(DAY_MS);
    Duration::from_millis(u64::try_from(remaining).unwrap_or(0))
}

/// The wall clock in Unix milliseconds, for [`refusal_floor`].
pub(crate) fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// Capped exponential backoff with jitter for catalog reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RetryBackoff {
    failures: u32,
    until: Option<Instant>,
}

impl RetryBackoff {
    /// The wait before attempt `failures + 1`, before jitter.
    pub(crate) fn base_delay(signal: BackoffSignal, failures: u32) -> Duration {
        let (base, cap) = match signal {
            BackoffSignal::Transient => (REFRESH_RETRY_BASE, REFRESH_RETRY_CAP),
            BackoffSignal::RateLimited => (RATE_LIMIT_RETRY_BASE, RATE_LIMIT_RETRY_CAP),
        };
        let exponent = failures.saturating_sub(1).min(16);
        base.saturating_mul(1u32 << exponent).min(cap)
    }

    /// Records a failure. `jitter` is in `[0, 1)` and spreads the wait over
    /// ±25% (never above the cap). Returns the wait when an automatic retry is
    /// still allowed, `None` once the retry budget is spent or the signal says
    /// not to retry on our own.
    pub(crate) fn on_failure(
        &mut self,
        now: Instant,
        signal: BackoffSignal,
        jitter: f64,
    ) -> Option<Duration> {
        self.failures = self.failures.saturating_add(1);
        let base = Self::base_delay(signal, self.failures);
        let cap = match signal {
            BackoffSignal::Transient => REFRESH_RETRY_CAP,
            BackoffSignal::RateLimited => RATE_LIMIT_RETRY_CAP,
        };
        let factor = 0.75 + 0.5 * jitter.clamp(0.0, 1.0);
        let delay = base.mul_f64(factor).min(cap);
        let candidate = now + delay;
        let held_longer = self.until.is_some_and(|existing| existing > candidate);
        self.until = Some(
            self.until
                .map_or(candidate, |existing| existing.max(candidate)),
        );
        (signal == BackoffSignal::Transient
            && !held_longer
            && self.failures <= REFRESH_MAX_AUTO_RETRIES)
            .then_some(delay)
    }

    pub(crate) fn on_success(&mut self) {
        self.failures = 0;
        self.until = None;
    }

    /// Holds every read back for at least `floor` from `now` (see
    /// [`refusal_floor`]). Only a success clears it.
    pub(crate) fn hold_for(&mut self, now: Instant, floor: Duration) {
        let floor = now + floor;
        self.until = Some(self.until.map_or(floor, |until| until.max(floor)));
    }

    pub(crate) fn failures(&self) -> u32 {
        self.failures
    }

    /// No catalog read may start before this instant.
    pub(crate) fn blocked_until(&self) -> Option<Instant> {
        self.until
    }
}

/// A source of jitter in `[0, 1)` without a random-number dependency.
pub(crate) fn clock_jitter() -> f64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.subsec_nanos())
        .unwrap_or(0);
    // Mix the low bits so consecutive calls spread over the whole range.
    let mixed = nanos.wrapping_mul(2_654_435_761);
    f64::from(mixed) / (f64::from(u32::MAX) + 1.0)
}

/// What the refresh worker should do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefreshStep {
    /// Nothing is queued; the worker exits.
    Exit,
    /// Something is queued but not due yet.
    Wait(Duration),
    /// Run one pass now.
    Run { include_workspaces: bool },
}

/// Single-flight, debounced, paced scheduler for the catalog read
/// (`ListSessions` + `GetSidebarOrganization`, and `ListWorkspaces` when
/// asked). At most one pass runs and at most one is queued behind it; any
/// number of requests while one is queued only move its deadline.
#[derive(Debug, Default)]
pub(crate) struct RefreshScheduler {
    worker_running: bool,
    queued_since: Option<Instant>,
    last_request: Option<Instant>,
    prompt: bool,
    include_workspaces: bool,
    last_started: Option<Instant>,
    last_finished: Option<Instant>,
    last_succeeded: Option<Instant>,
    succeeded_on_connection: Option<u64>,
    backoff: RetryBackoff,
}

impl RefreshScheduler {
    /// Queues a pass. Returns `true` when no worker is running and the caller
    /// must start one; otherwise the caller only needs to wake it.
    pub(crate) fn request(
        &mut self,
        now: Instant,
        urgency: RefreshUrgency,
        include_workspaces: bool,
    ) -> bool {
        if self.queued_since.is_none() {
            self.queued_since = Some(now);
        }
        self.last_request = Some(now);
        self.prompt |= urgency == RefreshUrgency::Prompt;
        self.include_workspaces |= include_workspaces;
        let start = !self.worker_running;
        self.worker_running = true;
        start
    }

    /// Upgrades a queued pass to prompt urgency (for example on returning to
    /// the foreground with a read deferred while backgrounded).
    pub(crate) fn promote_queued(&mut self) -> bool {
        if self.queued_since.is_some() {
            self.prompt = true;
            true
        } else {
            false
        }
    }

    pub(crate) fn is_queued(&self) -> bool {
        self.queued_since.is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_worker_running(&self) -> bool {
        self.worker_running
    }

    #[cfg(test)]
    pub(crate) fn include_workspaces_queued(&self) -> bool {
        self.include_workspaces
    }

    /// When the queued pass may start, or `None` when nothing is queued.
    pub(crate) fn due_at(&self, foreground: bool) -> Option<Instant> {
        let queued_since = self.queued_since?;
        let last_request = self.last_request.unwrap_or(queued_since);
        let mut due = if self.prompt {
            queued_since + PROMPT_REFRESH_DELAY
        } else {
            let min_interval = if foreground {
                REFRESH_MIN_INTERVAL
            } else {
                REFRESH_BACKGROUND_MIN_INTERVAL
            };
            let trailing = (last_request + SIDEBAR_REFRESH_DEBOUNCE)
                .min(queued_since + SIDEBAR_REFRESH_MAX_WAIT);
            self.last_started
                .map_or(trailing, |started| trailing.max(started + min_interval))
        };
        if let Some(finished) = self.last_finished {
            let gap = if self.prompt {
                PROMPT_REFRESH_DELAY
            } else {
                REFRESH_MIN_GAP_AFTER_PASS
            };
            due = due.max(finished + gap);
        }
        if let Some(blocked) = self.backoff.blocked_until() {
            due = due.max(blocked);
        }
        Some(due)
    }

    /// The worker's next move. Clears `worker_running` on `Exit` so the next
    /// request starts a fresh worker.
    pub(crate) fn next_step(&mut self, now: Instant, foreground: bool) -> RefreshStep {
        let Some(due) = self.due_at(foreground) else {
            self.worker_running = false;
            return RefreshStep::Exit;
        };
        if due > now {
            return RefreshStep::Wait(due - now);
        }
        let include_workspaces = self.include_workspaces;
        self.queued_since = None;
        self.last_request = None;
        self.prompt = false;
        self.include_workspaces = false;
        self.last_started = Some(now);
        RefreshStep::Run { include_workspaces }
    }

    /// Ends the pass started by the last `Run`.
    pub(crate) fn finish_pass(&mut self, now: Instant) {
        self.last_finished = Some(now);
    }

    /// The worker was dropped (service shut down) without finishing.
    pub(crate) fn abandon_worker(&mut self) {
        self.worker_running = false;
    }

    /// Records a successful catalog read on connection `connection`.
    pub(crate) fn note_success(&mut self, now: Instant, connection: u64) {
        self.last_succeeded = Some(now);
        self.succeeded_on_connection = Some(connection);
        self.backoff.on_success();
    }

    /// Records a failed catalog read. Returns `true` when an automatic retry
    /// should be queued (its start is held back by the backoff).
    pub(crate) fn note_failure(
        &mut self,
        now: Instant,
        signal: BackoffSignal,
        jitter: f64,
    ) -> bool {
        self.backoff.on_failure(now, signal, jitter).is_some()
    }

    pub(crate) fn backoff(&self) -> &RetryBackoff {
        &self.backoff
    }

    /// Holds the next pass back for at least `floor` (see [`refusal_floor`]).
    pub(crate) fn hold_for(&mut self, now: Instant, floor: Duration) {
        self.backoff.hold_for(now, floor);
    }

    /// Marks a worker as running without spawning one, so tests can observe
    /// what requests queue behind it.
    #[cfg(test)]
    pub(crate) fn simulate_running_worker(&mut self) {
        self.worker_running = true;
    }

    /// Whether a resume on connection `connection` can skip the catalog read.
    pub(crate) fn catalog_fresh(&self, now: Instant, connection: u64) -> bool {
        !self.is_queued()
            && self.succeeded_on_connection == Some(connection)
            && self
                .last_succeeded
                .is_some_and(|at| now.saturating_duration_since(at) < RESUME_CATALOG_FRESH_FOR)
    }
}

/// What a resume-like wake (foreground, screen-on, user-present) should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResumeAction {
    /// Merged into a wake handled moments ago.
    Ignore,
    /// The socket is not online: reconnect.
    Reconnect,
    /// Ping the socket; the catalog is fresh or the app is not visible.
    ProbeOnly,
    /// Ping the socket and read the catalog.
    ProbeAndRefresh,
    /// The socket was probed moments ago by a wake that arrived while the app
    /// was not visible (screen-on before unlock); the app is visible now and
    /// the catalog is stale, so read it without probing again.
    RefreshOnly,
}

/// Merges resume triggers into one per [`RESUME_DEDUP_WINDOW`].
///
/// The socket probe and the foreground catalog read are deduplicated
/// separately: screen-on fires while the app is still hidden and only probes,
/// and the unlock that follows a few seconds later must still be allowed to
/// refresh what the user is about to look at.
#[derive(Debug, Default)]
pub(crate) struct ResumeGate {
    /// The last wake that probed or reconnected the socket.
    last_probe: Option<Instant>,
    /// The last wake that arrived while the app was visible (and so decided
    /// whether the catalog needed a read).
    last_foreground: Option<Instant>,
}

impl ResumeGate {
    pub(crate) fn decide(
        &mut self,
        now: Instant,
        online: bool,
        foreground: bool,
        catalog_fresh: bool,
    ) -> ResumeAction {
        let recent = |at: Option<Instant>| {
            at.is_some_and(|at| now.saturating_duration_since(at) < RESUME_DEDUP_WINDOW)
        };
        let probe_due = !recent(self.last_probe);
        let foreground_due = foreground && !recent(self.last_foreground);
        if probe_due {
            self.last_probe = Some(now);
        }
        if foreground_due {
            self.last_foreground = Some(now);
        }
        if !online {
            // A reconnect reads the catalog itself; one already under way (or
            // the failed probe that started it) covers a later visible wake.
            return if probe_due {
                ResumeAction::Reconnect
            } else {
                ResumeAction::Ignore
            };
        }
        let refresh = foreground_due && !catalog_fresh;
        match (probe_due, refresh) {
            (true, true) => ResumeAction::ProbeAndRefresh,
            (true, false) => ResumeAction::ProbeOnly,
            (false, true) => ResumeAction::RefreshOnly,
            (false, false) => ResumeAction::Ignore,
        }
    }

    /// Forgets the last wake, so the next one is handled.
    #[cfg(test)]
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The refetches a batch of lag notices asks for, merged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LagPlan {
    /// Re-read the session catalog.
    pub(crate) catalog: bool,
    /// Some transcript lagged: every cached transcript is stale.
    pub(crate) timeline: bool,
    /// A timeline lag named no session (or more than
    /// [`LAG_MAX_NAMED_SESSIONS`] were named): the open transcript is re-read.
    pub(crate) timeline_unnamed: bool,
    /// The sessions timeline lags named. Older runtimes stream every session
    /// and lag them independently, so one batch can name several.
    pub(crate) timeline_sessions: BTreeSet<String>,
    /// Re-read the open session's runtime selection, once.
    pub(crate) runtime: bool,
    pub(crate) files: bool,
    pub(crate) git: bool,
    pub(crate) management: bool,
    /// The lag named no stream we can refetch narrowly (Terminal,
    /// notifications, an unknown topic).
    pub(crate) unscoped: bool,
}

impl LagPlan {
    /// Folds one lag notice into the plan. `covered_by_connect` is set for
    /// resyncs the handshake queued before the reconnect's own catalog and
    /// transcript reads ran: those reads already answered them.
    pub(crate) fn absorb(
        &mut self,
        stream: BackendEventStream,
        refetch: &BackendRefetch,
        covered_by_connect: bool,
    ) {
        let mut scoped = false;
        if refetch.timeline || stream == BackendEventStream::Timeline {
            scoped = true;
            if !covered_by_connect {
                self.timeline = true;
                match refetch.session_id.as_ref() {
                    Some(session_id) if !self.timeline_unnamed => {
                        self.timeline_sessions
                            .insert(session_id.as_str().to_owned());
                        if self.timeline_sessions.len() > LAG_MAX_NAMED_SESSIONS {
                            self.timeline_sessions.clear();
                            self.timeline_unnamed = true;
                        }
                    }
                    Some(_) => {}
                    None => {
                        self.timeline_sessions.clear();
                        self.timeline_unnamed = true;
                    }
                }
            }
        }
        if refetch.runtime
            || refetch.runtime_selection
            || matches!(
                stream,
                BackendEventStream::Runtime | BackendEventStream::RuntimeSelection
            )
        {
            scoped = true;
            self.runtime = true;
        }
        match refetch.projection {
            Some(BackendProjection::Sidebar) => {
                scoped = true;
                self.catalog |= !covered_by_connect;
            }
            Some(BackendProjection::Files) => {
                scoped = true;
                self.files = true;
            }
            Some(BackendProjection::Git) => {
                scoped = true;
                self.git = true;
            }
            Some(BackendProjection::Management) => {
                scoped = true;
                self.management = true;
            }
            Some(BackendProjection::Usage) => scoped = true,
            None => {}
        }
        if stream == BackendEventStream::Usage {
            scoped = true;
        }
        if !scoped {
            self.unscoped = true;
            self.catalog |= !covered_by_connect;
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The open session, when the batch says its transcript must be re-read:
    /// a lag named it, or named no session at all. A batch that only named
    /// other sessions leaves the open transcript alone (their caches are
    /// marked stale), however the notices were ordered.
    pub(crate) fn timeline_target<'a>(&self, active: Option<&'a str>) -> Option<&'a str> {
        let active = active?;
        (self.timeline && (self.timeline_unnamed || self.timeline_sessions.contains(active)))
            .then_some(active)
    }
}

/// The live-event scope the phone asks the runtime for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveScope {
    pub(crate) topics: Vec<String>,
    /// `agent_session` events are limited to these sessions.
    pub(crate) session_ids: Vec<String>,
}

impl LiveScope {
    /// Foreground: every topic, timeline events for the open session only.
    /// Background: no timeline events and only the topics that matter while
    /// nothing is on screen.
    pub(crate) fn for_state(foreground: bool, active: Option<&str>) -> Self {
        let topics = if foreground {
            FOREGROUND_TOPICS
        } else {
            BACKGROUND_TOPICS
        };
        let session_ids = match active {
            Some(active) if foreground => vec![active.to_owned()],
            _ => Vec::new(),
        };
        Self {
            topics: topics.iter().map(|topic| (*topic).to_owned()).collect(),
            session_ids,
        }
    }

    pub(crate) fn includes_session(&self, session_id: &str) -> bool {
        self.session_ids.iter().any(|id| id == session_id)
    }

    pub(crate) fn includes_topic(&self, topic: &str) -> bool {
        self.topics.iter().any(|candidate| candidate == topic)
    }
}

/// What changed between the scope the runtime last accepted and the new one.
/// `previous` is `None` right after a (re)connect, when the handshake
/// subscribed to every topic and every session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScopeTransition {
    /// The open session was outside the previous scope, so live items may have
    /// been missed: re-read its trailing turn.
    pub(crate) reload_active: bool,
    /// Files, Git, or Runtime events were not delivered: their caches are stale.
    pub(crate) panels_stale: bool,
}

impl ScopeTransition {
    pub(crate) fn between(
        previous: Option<&LiveScope>,
        next: &LiveScope,
        active: Option<&str>,
    ) -> Self {
        let Some(previous) = previous else {
            return Self::default();
        };
        let reload_active = active.is_some_and(|active| {
            next.includes_session(active) && !previous.includes_session(active)
        });
        let panels_stale = ["file", "git", "runtime"]
            .into_iter()
            .any(|topic| next.includes_topic(topic) && !previous.includes_topic(topic));
        Self {
            reload_active,
            panels_stale,
        }
    }
}

/// Retry schedule for a live-scope update the runtime did not accept.
///
/// A failed update leaves the phone on whatever scope the runtime last
/// accepted; coming back to the foreground on the background scope would
/// leave the open transcript without live events. The task retries a few
/// times on a doubling schedule, then the heartbeat re-drives it whenever
/// [`LiveScopeRetry::due`] says so, so a transport that keeps refusing costs
/// at most one update per [`LIVE_SCOPE_RETRY_CAP`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LiveScopeRetry {
    failures: u32,
    not_before: Option<Instant>,
}

impl LiveScopeRetry {
    /// Records a failed update. Returns the wait before the task retries on
    /// its own, or `None` when the retry is left to the heartbeat (the inline
    /// budget is spent, or the Relay is rate-limiting the phone).
    pub(crate) fn on_failure(
        &mut self,
        now: Instant,
        signal: Option<BackoffSignal>,
    ) -> Option<Duration> {
        self.failures = self.failures.saturating_add(1);
        let delay = match signal {
            Some(BackoffSignal::RateLimited) => {
                RetryBackoff::base_delay(BackoffSignal::RateLimited, self.failures)
            }
            _ => {
                let exponent = self.failures.saturating_sub(1).min(16);
                LIVE_SCOPE_RETRY_BASE
                    .saturating_mul(1u32 << exponent)
                    .min(LIVE_SCOPE_RETRY_CAP)
            }
        };
        let candidate = now + delay;
        let held_longer = self.not_before.is_some_and(|existing| existing > candidate);
        self.not_before = Some(
            self.not_before
                .map_or(candidate, |existing| existing.max(candidate)),
        );
        (signal != Some(BackoffSignal::RateLimited)
            && !held_longer
            && self.failures <= LIVE_SCOPE_MAX_INLINE_RETRIES)
            .then_some(delay)
    }

    /// Holds the next attempt back for at least `floor` (see
    /// [`refusal_floor`]).
    pub(crate) fn hold_for(&mut self, now: Instant, floor: Duration) {
        let floor = now + floor;
        self.not_before = Some(self.not_before.map_or(floor, |at| at.max(floor)));
    }

    /// The runtime accepted a scope, or a new socket started from scratch.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether another attempt may start at `now`.
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.not_before.is_none_or(|at| now >= at)
    }

    #[cfg(test)]
    pub(crate) fn failures(&self) -> u32 {
        self.failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// Simulates the worker loop against a list of request instants and
    /// returns the instants at which passes started. Each pass takes `pass`.
    fn simulate(
        requests: &[(Duration, RefreshUrgency)],
        pass: Duration,
        foreground: bool,
        horizon: Duration,
    ) -> Vec<Duration> {
        let origin = Instant::now();
        let mut scheduler = RefreshScheduler::default();
        let mut starts = Vec::new();
        let mut pending = requests.to_vec();
        pending.sort_by_key(|(at, _)| *at);
        let mut pending = pending.into_iter().peekable();
        let mut now = Duration::ZERO;
        let mut pass_ends: Option<Duration> = None;
        let step = ms(10);
        while now <= horizon {
            while let Some((at, urgency)) = pending.peek().copied() {
                if at > now {
                    break;
                }
                scheduler.request(origin + at, urgency, false);
                pending.next();
            }
            if let Some(end) = pass_ends
                && end <= now
            {
                scheduler.finish_pass(origin + end);
                pass_ends = None;
            }
            if pass_ends.is_none() && scheduler.is_worker_running() {
                match scheduler.next_step(origin + now, foreground) {
                    RefreshStep::Run { .. } => {
                        starts.push(now);
                        pass_ends = Some(now + pass);
                    }
                    RefreshStep::Wait(_) | RefreshStep::Exit => {}
                }
            }
            now += step;
        }
        starts
    }

    #[test]
    fn burst_of_invalidations_runs_one_trailing_pass() {
        let burst = (0..25)
            .map(|i| (ms(i * 20), RefreshUrgency::Invalidation))
            .collect::<Vec<_>>();
        let starts = simulate(&burst, ms(300), true, Duration::from_secs(10));
        assert_eq!(starts.len(), 1, "{starts:?}");
        // Trailing edge: after the last invalidation (480 ms) plus the debounce.
        assert!(
            starts[0] >= ms(480) + SIDEBAR_REFRESH_DEBOUNCE,
            "{starts:?}"
        );
    }

    #[test]
    fn invalidations_during_a_pass_queue_at_most_one_more() {
        // A pass takes 2 s; 40 invalidations land while it runs.
        let mut requests = vec![(ms(0), RefreshUrgency::Invalidation)];
        requests.extend((0..40).map(|i| (ms(800 + i * 25), RefreshUrgency::Invalidation)));
        let starts = simulate(&requests, ms(2_000), true, Duration::from_secs(20));
        assert_eq!(starts.len(), 2, "{starts:?}");
        // Never back to back: the second pass waits at least the minimum gap
        // after the first one ended.
        assert!(starts[1] >= starts[0] + ms(2_000) + REFRESH_MIN_GAP_AFTER_PASS);
    }

    #[test]
    fn continuous_invalidations_are_paced_not_starved() {
        // A runtime that invalidates every 250 ms for 60 s.
        let requests = (0..240)
            .map(|i| (ms(i * 250), RefreshUrgency::Invalidation))
            .collect::<Vec<_>>();
        let starts = simulate(&requests, ms(400), true, Duration::from_secs(70));
        // At most one pass per REFRESH_MIN_INTERVAL, but the list still moves.
        assert!(starts.len() >= 15, "starved: {starts:?}");
        assert!(starts.len() <= 21, "too many passes: {}", starts.len());
        for pair in starts.windows(2) {
            assert!(pair[1] - pair[0] >= REFRESH_MIN_INTERVAL, "{pair:?}");
        }
        // Before: one pass per (200 ms + 400 ms latency) = ~100 passes/min.
    }

    #[test]
    fn single_invalidation_refreshes_promptly() {
        let starts = simulate(
            &[(ms(0), RefreshUrgency::Invalidation)],
            ms(300),
            true,
            Duration::from_secs(5),
        );
        assert_eq!(starts.len(), 1);
        assert!(starts[0] <= SIDEBAR_REFRESH_DEBOUNCE + ms(20), "{starts:?}");
    }

    #[test]
    fn prompt_requests_skip_debounce_and_pacing() {
        let starts = simulate(
            &[
                (ms(0), RefreshUrgency::Invalidation),
                (ms(1_500), RefreshUrgency::Prompt),
            ],
            ms(100),
            true,
            Duration::from_secs(5),
        );
        assert_eq!(starts.len(), 2, "{starts:?}");
        assert!(
            starts[1] <= ms(1_500) + PROMPT_REFRESH_DELAY + ms(20),
            "{starts:?}"
        );
    }

    #[test]
    fn background_invalidations_use_the_long_interval() {
        let requests = (0..240)
            .map(|i| (ms(i * 250), RefreshUrgency::Invalidation))
            .collect::<Vec<_>>();
        let starts = simulate(&requests, ms(400), false, Duration::from_secs(70));
        assert!(starts.len() <= 3, "{starts:?}");
        for pair in starts.windows(2) {
            assert!(pair[1] - pair[0] >= REFRESH_BACKGROUND_MIN_INTERVAL);
        }
    }

    #[test]
    fn worker_exits_when_nothing_is_queued_and_restarts_on_request() {
        let now = Instant::now();
        let mut scheduler = RefreshScheduler::default();
        assert!(scheduler.request(now, RefreshUrgency::Invalidation, false));
        // A second request while the worker runs does not start another.
        assert!(!scheduler.request(now, RefreshUrgency::Invalidation, true));
        assert!(matches!(
            scheduler.next_step(now, true),
            RefreshStep::Wait(_)
        ));
        let due = scheduler.due_at(true).unwrap();
        assert_eq!(
            scheduler.next_step(due, true),
            RefreshStep::Run {
                include_workspaces: true
            }
        );
        scheduler.finish_pass(due);
        assert_eq!(scheduler.next_step(due, true), RefreshStep::Exit);
        assert!(!scheduler.is_worker_running());
        assert!(scheduler.request(due, RefreshUrgency::Invalidation, false));
    }

    #[test]
    fn retry_backoff_doubles_with_jitter_and_caps() {
        let now = Instant::now();
        let mut backoff = RetryBackoff::default();
        let mut previous = Duration::ZERO;
        for attempt in 1..=REFRESH_MAX_AUTO_RETRIES {
            let delay = backoff
                .on_failure(now, BackoffSignal::Transient, 0.5)
                .expect("within the retry budget");
            let base = RetryBackoff::base_delay(BackoffSignal::Transient, attempt);
            assert_eq!(delay, base, "jitter 0.5 is the midpoint");
            assert!(delay >= previous);
            assert!(delay <= REFRESH_RETRY_CAP);
            previous = delay;
        }
        assert_eq!(
            RetryBackoff::base_delay(BackoffSignal::Transient, 1),
            REFRESH_RETRY_BASE
        );
        assert_eq!(
            RetryBackoff::base_delay(BackoffSignal::Transient, 2),
            REFRESH_RETRY_BASE * 2
        );
        assert_eq!(
            RetryBackoff::base_delay(BackoffSignal::Transient, 30),
            REFRESH_RETRY_CAP
        );
        // The budget is spent: no more automatic retries, but the backoff
        // still holds later reads back.
        assert_eq!(backoff.on_failure(now, BackoffSignal::Transient, 0.5), None);
        assert!(backoff.blocked_until().is_some_and(|until| until > now));
        // Jitter stays within ±25% and never exceeds the cap.
        for jitter in [0.0, 0.25, 0.999] {
            let mut probe = RetryBackoff::default();
            let delay = probe
                .on_failure(now, BackoffSignal::Transient, jitter)
                .unwrap();
            assert!(delay >= REFRESH_RETRY_BASE.mul_f64(0.75));
            assert!(delay <= REFRESH_RETRY_BASE.mul_f64(1.25));
        }
        let mut capped = RetryBackoff::default();
        for _ in 0..20 {
            let _ = capped.on_failure(now, BackoffSignal::Transient, 0.999);
        }
        assert!(capped.blocked_until().unwrap() <= now + REFRESH_RETRY_CAP);
        backoff.on_success();
        assert_eq!(backoff.failures(), 0);
        assert_eq!(backoff.blocked_until(), None);
    }

    #[test]
    fn rate_limits_back_off_long_and_never_auto_retry() {
        let now = Instant::now();
        let mut backoff = RetryBackoff::default();
        assert_eq!(
            backoff.on_failure(now, BackoffSignal::RateLimited, 0.5),
            None
        );
        assert_eq!(backoff.blocked_until(), Some(now + RATE_LIMIT_RETRY_BASE));
        for _ in 0..20 {
            let _ = backoff.on_failure(now, BackoffSignal::RateLimited, 0.999);
        }
        assert!(backoff.blocked_until().unwrap() <= now + RATE_LIMIT_RETRY_CAP);
    }

    #[test]
    fn backoff_signals_are_classified() {
        let signal = |code: &str| backoff_signal(&BackendError::failed(code, "x"));
        assert_eq!(signal("remote_rpc_timeout"), Some(BackoffSignal::Transient));
        assert_eq!(
            signal("remote_rpc_concurrency_limit"),
            Some(BackoffSignal::Transient)
        );
        assert_eq!(signal("relay_rate_limit"), Some(BackoffSignal::RateLimited));
        assert_eq!(
            signal("remote_rate_limited"),
            Some(BackoffSignal::RateLimited)
        );
        assert_eq!(
            signal(vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE),
            Some(BackoffSignal::RateLimited)
        );
        assert_eq!(
            signal(vibex_core::RELAY_NETWORK_BLOCKED_CODE),
            Some(BackoffSignal::RateLimited)
        );
        assert_eq!(
            signal(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE),
            Some(BackoffSignal::RateLimited)
        );
        assert_eq!(signal("remote_socket_down"), None);
    }

    #[test]
    fn relay_bans_and_spent_allowances_never_retry_on_their_own() {
        let now = Instant::now();
        for code in [
            vibex_core::RELAY_NETWORK_BLOCKED_CODE,
            vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE,
        ] {
            let error = BackendError::offline(code, "refused");
            let signal = backoff_signal(&error).expect("a back-off signal");
            let mut scheduler = RefreshScheduler::default();
            assert!(!scheduler.note_failure(now, signal, 0.5), "{code}");
            assert!(
                scheduler
                    .backoff()
                    .blocked_until()
                    .is_some_and(|until| until >= now + RATE_LIMIT_RETRY_BASE.mul_f64(0.75)),
                "{code}"
            );
            let mut live = LiveScopeRetry::default();
            assert_eq!(live.on_failure(now, Some(signal)), None, "{code}");
        }
    }

    #[test]
    fn a_spent_daily_allowance_holds_reads_until_00_00_utc() {
        const DAY_MS: i64 = 24 * 60 * 60 * 1000;
        let spent = BackendError::offline(vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE, "x");
        let banned = BackendError::offline(vibex_core::RELAY_NETWORK_BLOCKED_CODE, "x");
        // 18:00 UTC: six hours to the reset.
        let evening = 3 * DAY_MS + 18 * 60 * 60 * 1000;
        assert_eq!(
            refusal_floor(&spent, evening),
            Some(Duration::from_secs(6 * 60 * 60))
        );
        assert_eq!(
            until_next_utc_day(3 * DAY_MS),
            Duration::from_millis(DAY_MS as u64)
        );
        assert_eq!(until_next_utc_day(4 * DAY_MS - 1), ms(1));
        // A ban lifts on the Relay's own schedule: the backoff covers it.
        assert_eq!(refusal_floor(&banned, evening), None);
        assert_eq!(
            refusal_floor(&BackendError::failed("relay_rate_limit", "x"), evening),
            None
        );

        // The floor outlasts the rate-limit cap; only a success clears it.
        let now = Instant::now();
        let floor = refusal_floor(&spent, evening).unwrap();
        let mut scheduler = RefreshScheduler::default();
        scheduler.note_failure(now, BackoffSignal::RateLimited, 0.5);
        scheduler.hold_for(now, floor);
        scheduler.request(now, RefreshUrgency::Prompt, false);
        assert_eq!(scheduler.due_at(true), Some(now + floor));
        assert!(now + floor > now + RATE_LIMIT_RETRY_CAP);
        scheduler.note_success(now, 1);
        assert!(scheduler.due_at(true).unwrap() <= now + PROMPT_REFRESH_DELAY);

        let mut live = LiveScopeRetry::default();
        let _ = live.on_failure(now, Some(BackoffSignal::RateLimited));
        live.hold_for(now, floor);
        assert!(!live.due(now + RATE_LIMIT_RETRY_CAP));
        assert!(live.due(now + floor));
    }

    #[test]
    fn failing_passes_are_capped_not_looped_every_two_seconds() {
        // The old loop re-read every 2 s forever. Now: 5 automatic retries on
        // a doubling schedule, then nothing until something new asks.
        let origin = Instant::now();
        let mut scheduler = RefreshScheduler::default();
        let mut now = origin;
        scheduler.request(now, RefreshUrgency::Prompt, false);
        let mut passes = 0;
        while now < origin + Duration::from_secs(600) {
            match scheduler.next_step(now, true) {
                RefreshStep::Run { .. } => {
                    passes += 1;
                    scheduler.finish_pass(now);
                    if scheduler.note_failure(now, BackoffSignal::Transient, 0.5) {
                        scheduler.request(now, RefreshUrgency::Prompt, false);
                    }
                }
                RefreshStep::Wait(wait) => now += wait,
                RefreshStep::Exit => break,
            }
        }
        assert_eq!(passes, 1 + REFRESH_MAX_AUTO_RETRIES as usize);
        // A later invalidation still waits out the capped backoff.
        scheduler.request(now, RefreshUrgency::Invalidation, false);
        let due = scheduler.due_at(true).unwrap();
        assert!(due >= scheduler.backoff().blocked_until().unwrap());
    }

    #[test]
    fn resume_triggers_merge_and_skip_fresh_catalogs() {
        let now = Instant::now();
        let mut gate = ResumeGate::default();
        assert_eq!(
            gate.decide(now, true, true, false),
            ResumeAction::ProbeAndRefresh
        );
        // Screen-on, user-present, and lifecycle-active fire together.
        assert_eq!(
            gate.decide(now + ms(30), true, true, false),
            ResumeAction::Ignore
        );
        assert_eq!(
            gate.decide(now + ms(900), false, true, false),
            ResumeAction::Ignore
        );
        let later = now + RESUME_DEDUP_WINDOW;
        assert_eq!(
            gate.decide(later, true, true, true),
            ResumeAction::ProbeOnly
        );
        let later = later + RESUME_DEDUP_WINDOW;
        assert_eq!(
            gate.decide(later, true, false, false),
            ResumeAction::ProbeOnly
        );
        let later = later + RESUME_DEDUP_WINDOW;
        assert_eq!(
            gate.decide(later, false, true, true),
            ResumeAction::Reconnect
        );
        gate.reset();
        assert_eq!(
            gate.decide(later, true, true, false),
            ResumeAction::ProbeAndRefresh
        );
    }

    #[test]
    fn screen_on_probe_does_not_swallow_the_unlock_refresh() {
        // Screen-on fires while the app is hidden, the user unlocks 1-4 s
        // later, and the catalog was last read well over 30 s ago.
        for unlock_after in [ms(1_000), ms(2_500), ms(4_000), ms(4_999)] {
            let now = Instant::now();
            let mut gate = ResumeGate::default();
            assert_eq!(
                gate.decide(now, true, false, false),
                ResumeAction::ProbeOnly,
                "screen-on only probes"
            );
            let unlock = now + unlock_after;
            assert_eq!(
                gate.decide(unlock, true, true, false),
                ResumeAction::RefreshOnly,
                "unlock after {unlock_after:?} refreshes without a second probe"
            );
            // Lifecycle-active and user-present that fire with the unlock
            // merge into it (while the screen-on probe still covers them).
            if unlock_after + ms(900) >= RESUME_DEDUP_WINDOW {
                continue;
            }
            assert_eq!(
                gate.decide(unlock + ms(50), true, true, false),
                ResumeAction::Ignore
            );
            assert_eq!(
                gate.decide(unlock + ms(900), true, false, false),
                ResumeAction::Ignore
            );
        }

        // A fresh catalog still needs nothing on unlock.
        let now = Instant::now();
        let mut gate = ResumeGate::default();
        assert_eq!(
            gate.decide(now, true, false, false),
            ResumeAction::ProbeOnly
        );
        assert_eq!(
            gate.decide(now + ms(2_000), true, true, true),
            ResumeAction::Ignore
        );

        // Screen-on found the socket down and reconnected; the reconnect reads
        // the catalog itself, so an unlock while it is still connecting does
        // not start a second reconnect.
        let now = Instant::now();
        let mut gate = ResumeGate::default();
        assert_eq!(
            gate.decide(now, false, false, false),
            ResumeAction::Reconnect
        );
        assert_eq!(
            gate.decide(now + ms(2_000), false, true, false),
            ResumeAction::Ignore
        );
        // Past the window the socket is probed again.
        assert_eq!(
            gate.decide(now + RESUME_DEDUP_WINDOW, true, true, false),
            ResumeAction::ProbeOnly,
            "the unlock 2 s in already decided the visible refresh"
        );
        assert_eq!(
            gate.decide(now + RESUME_DEDUP_WINDOW * 2, true, true, false),
            ResumeAction::ProbeAndRefresh
        );
    }

    #[test]
    fn live_scope_retries_inline_then_defers_to_the_heartbeat() {
        let now = Instant::now();
        let mut retry = LiveScopeRetry::default();
        assert!(retry.due(now));
        let mut previous = Duration::ZERO;
        for attempt in 1..=LIVE_SCOPE_MAX_INLINE_RETRIES {
            let wait = retry
                .on_failure(now, Some(BackoffSignal::Transient))
                .expect("within the inline budget");
            assert!(wait > previous, "attempt {attempt}: {wait:?}");
            assert!(!retry.due(now));
            assert!(retry.due(now + wait));
            previous = wait;
        }
        assert_eq!(previous, LIVE_SCOPE_RETRY_BASE * 8);
        // Past the inline budget the heartbeat re-drives it, still spaced out.
        assert_eq!(retry.on_failure(now, None), None);
        assert!(!retry.due(now + LIVE_SCOPE_RETRY_BASE * 15));
        assert!(retry.due(now + LIVE_SCOPE_RETRY_BASE * 16));
        for _ in 0..30 {
            let _ = retry.on_failure(now, None);
        }
        assert!(retry.due(now + LIVE_SCOPE_RETRY_CAP));
        assert_eq!(retry.failures(), LIVE_SCOPE_MAX_INLINE_RETRIES + 31);
        retry.reset();
        assert!(retry.due(now));
        assert_eq!(retry.failures(), 0);

        // A rate limit is never retried inline, and waits it out.
        let mut limited = LiveScopeRetry::default();
        assert_eq!(
            limited.on_failure(now, Some(BackoffSignal::RateLimited)),
            None
        );
        assert!(!limited.due(now + RATE_LIMIT_RETRY_BASE - ms(1)));
        assert!(limited.due(now + RATE_LIMIT_RETRY_BASE));
    }

    #[test]
    fn catalog_freshness_requires_same_connection_and_recent_success() {
        let now = Instant::now();
        let mut scheduler = RefreshScheduler::default();
        assert!(!scheduler.catalog_fresh(now, 1));
        scheduler.note_success(now, 1);
        assert!(scheduler.catalog_fresh(now + ms(1_000), 1));
        assert!(
            !scheduler.catalog_fresh(now + ms(1_000), 2),
            "socket dropped"
        );
        assert!(!scheduler.catalog_fresh(now + RESUME_CATALOG_FRESH_FOR, 1));
        scheduler.request(now, RefreshUrgency::Invalidation, false);
        assert!(!scheduler.catalog_fresh(now + ms(1_000), 1), "read pending");
    }

    fn refetch(domain: &str) -> (BackendEventStream, BackendRefetch) {
        let projection = match domain {
            "file" => Some(BackendProjection::Files),
            "git" => Some(BackendProjection::Git),
            "sidebar" => Some(BackendProjection::Sidebar),
            "provider" | "device" | "scheduled" | "automation" => {
                Some(BackendProjection::Management)
            }
            _ => None,
        };
        let stream = match domain {
            "agent_session" => BackendEventStream::Timeline,
            "runtime" => BackendEventStream::Runtime,
            _ => BackendEventStream::Fanout,
        };
        (
            stream,
            BackendRefetch {
                session_id: None,
                timeline: domain == "agent_session",
                runtime: domain == "runtime",
                runtime_selection: domain == "runtime",
                projection,
            },
        )
    }

    #[test]
    fn lag_hints_select_only_the_streams_that_lagged() {
        let mut plan = LagPlan::default();
        let (stream, hint) = refetch("git");
        plan.absorb(stream, &hint, false);
        assert_eq!(
            plan,
            LagPlan {
                git: true,
                ..LagPlan::default()
            }
        );

        let mut plan = LagPlan::default();
        let (stream, hint) = refetch("agent_session");
        plan.absorb(stream, &hint, false);
        assert!(plan.timeline && !plan.catalog && !plan.runtime);

        let mut plan = LagPlan::default();
        let (stream, hint) = refetch("sidebar");
        plan.absorb(stream, &hint, false);
        assert!(plan.catalog && !plan.timeline && !plan.runtime);

        let mut plan = LagPlan::default();
        let (stream, hint) = refetch("terminal");
        plan.absorb(stream, &hint, false);
        assert!(plan.unscoped && plan.catalog);
    }

    fn named_timeline_lag(session_id: &vibex_core::VibexSessionId) -> BackendRefetch {
        BackendRefetch {
            session_id: Some(session_id.clone()),
            timeline: true,
            runtime: false,
            runtime_selection: false,
            projection: None,
        }
    }

    #[test]
    fn lag_batch_prefers_the_open_session_over_the_last_named_one() {
        let active = vibex_core::VibexSessionId::new();
        let other = vibex_core::VibexSessionId::new();
        let another = vibex_core::VibexSessionId::new();

        // An older runtime lags the open session and then two background
        // ones inside one batch window: the open one is still re-read.
        let mut plan = LagPlan::default();
        for session in [&active, &other, &another] {
            plan.absorb(
                BackendEventStream::Timeline,
                &named_timeline_lag(session),
                false,
            );
        }
        assert_eq!(
            plan.timeline_target(Some(active.as_str())),
            Some(active.as_str())
        );
        // Order does not matter.
        let mut reversed = LagPlan::default();
        for session in [&another, &other, &active] {
            reversed.absorb(
                BackendEventStream::Timeline,
                &named_timeline_lag(session),
                false,
            );
        }
        assert_eq!(reversed, plan);

        // Only background sessions lagged: the open transcript is left alone
        // (their caches are marked stale by the flush).
        let mut background = LagPlan::default();
        background.absorb(
            BackendEventStream::Timeline,
            &named_timeline_lag(&other),
            false,
        );
        assert!(background.timeline);
        assert_eq!(background.timeline_target(Some(active.as_str())), None);
        assert_eq!(background.timeline_target(None), None);

        // A lag that names no session covers the open one.
        let (stream, hint) = refetch("agent_session");
        background.absorb(stream, &hint, false);
        assert_eq!(
            background.timeline_target(Some(active.as_str())),
            Some(active.as_str())
        );

        // The named set stays small: past the cap it degrades to "unnamed".
        let mut flood = LagPlan::default();
        for _ in 0..=LAG_MAX_NAMED_SESSIONS {
            flood.absorb(
                BackendEventStream::Timeline,
                &named_timeline_lag(&vibex_core::VibexSessionId::new()),
                false,
            );
        }
        assert!(flood.timeline_unnamed && flood.timeline_sessions.is_empty());
        assert_eq!(
            flood.timeline_target(Some(active.as_str())),
            Some(active.as_str())
        );
    }

    #[test]
    fn a_resubscribe_storm_merges_into_one_refetch() {
        // A reconnect re-sends cursors and earns one resync per topic.
        let mut plan = LagPlan::default();
        for domain in FOREGROUND_TOPICS {
            let (stream, hint) = refetch(domain);
            plan.absorb(stream, &hint, false);
        }
        assert!(plan.catalog && plan.timeline && plan.runtime);
        assert!(plan.files && plan.git && plan.management);
        // The same storm, answered by the reconnect's own reads: only cheap
        // cache invalidation and one runtime read remain.
        let mut covered = LagPlan::default();
        for domain in FOREGROUND_TOPICS {
            let (stream, hint) = refetch(domain);
            covered.absorb(stream, &hint, true);
        }
        assert!(!covered.catalog && !covered.timeline);
        assert!(covered.runtime && covered.files && covered.git);
    }

    #[test]
    fn live_scope_narrows_to_the_open_session_and_drops_panels_in_background() {
        let foreground = LiveScope::for_state(true, Some("s1"));
        assert_eq!(foreground.session_ids, vec!["s1".to_owned()]);
        assert_eq!(foreground.topics.len(), FOREGROUND_TOPICS.len());

        let list = LiveScope::for_state(true, None);
        assert!(list.session_ids.is_empty());

        let background = LiveScope::for_state(false, Some("s1"));
        assert!(background.session_ids.is_empty());
        for dropped in ["runtime", "terminal", "file", "git"] {
            assert!(!background.includes_topic(dropped), "{dropped}");
        }
        for kept in ["agent_notification", "sidebar", "agent_session"] {
            assert!(background.includes_topic(kept), "{kept}");
        }
    }

    #[test]
    fn scope_transitions_reload_only_newly_included_sessions() {
        let s1 = LiveScope::for_state(true, Some("s1"));
        let s2 = LiveScope::for_state(true, Some("s2"));
        let background = LiveScope::for_state(false, Some("s1"));

        // Right after connect the handshake scope covered everything.
        assert_eq!(
            ScopeTransition::between(None, &s1, Some("s1")),
            ScopeTransition::default()
        );
        // Same session, same scope: nothing to do.
        assert_eq!(
            ScopeTransition::between(Some(&s1), &s1, Some("s1")),
            ScopeTransition::default()
        );
        // Switching sessions: the new one may have missed live items.
        let switched = ScopeTransition::between(Some(&s1), &s2, Some("s2"));
        assert!(switched.reload_active && !switched.panels_stale);
        // Going to the background drops nothing that needs a refetch now.
        assert_eq!(
            ScopeTransition::between(Some(&s1), &background, Some("s1")),
            ScopeTransition::default()
        );
        // Coming back: the transcript and the panels both missed events.
        let resumed = ScopeTransition::between(Some(&background), &s1, Some("s1"));
        assert!(resumed.reload_active && resumed.panels_stale);
    }

    #[test]
    fn reconnect_directive_holds_daily_allowance_and_backs_off_bans() {
        const DAY_MS: i64 = 24 * 60 * 60 * 1000;
        let mut strikes = 0;

        // Fatal official/relay traffic limits still require manual retry.
        assert_eq!(
            reconnect_directive(
                &BackendError::offline(
                    vibex_core::OFFICIAL_RELAY_TRAFFIC_LIMIT_EXCEEDED_CODE,
                    "quota reached",
                ),
                &mut strikes,
                0,
            ),
            ReconnectDirective::ManualOnly
        );

        // Daily allowance exhaustion holds until the next 00:00 UTC (with a
        // floor of RATE_LIMIT_RETRY_BASE right before midnight).
        let six_hours_left = DAY_MS - 6 * 3_600 * 1000;
        assert_eq!(
            reconnect_directive(
                &BackendError::offline(
                    vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE,
                    "daily allowance used",
                ),
                &mut strikes,
                six_hours_left,
            ),
            ReconnectDirective::Wait(Duration::from_secs(6 * 3_600))
        );
        assert_eq!(
            reconnect_directive(
                &BackendError::offline(
                    vibex_core::RELAY_DAILY_ALLOWANCE_EXHAUSTED_CODE,
                    "daily allowance used",
                ),
                &mut strikes,
                DAY_MS - 5_000,
            ),
            ReconnectDirective::Wait(RATE_LIMIT_RETRY_BASE)
        );

        // Network blocks escalate along the rate-limit ladder (30 s -> 600 s).
        strikes = 0;
        let blocked = BackendError::offline(vibex_core::RELAY_NETWORK_BLOCKED_CODE, "banned");
        assert_eq!(
            reconnect_directive(&blocked, &mut strikes, 0),
            ReconnectDirective::Wait(Duration::from_secs(30))
        );
        assert_eq!(
            reconnect_directive(&blocked, &mut strikes, 0),
            ReconnectDirective::Wait(Duration::from_secs(60))
        );
        for _ in 0..8 {
            let _ = reconnect_directive(&blocked, &mut strikes, 0);
        }
        assert_eq!(
            reconnect_directive(&blocked, &mut strikes, 0),
            ReconnectDirective::Wait(RATE_LIMIT_RETRY_CAP)
        );

        // Ordinary disconnects fall back to default backoff and clear strikes.
        assert_eq!(
            reconnect_directive(
                &BackendError::offline("remote_disconnected", "dropped"),
                &mut strikes,
                0,
            ),
            ReconnectDirective::Default
        );
        assert_eq!(strikes, 0);
    }

    #[test]
    fn hold_for_is_not_shortened_by_a_later_transient_failure() {
        let now = Instant::now();
        let hold = Duration::from_secs(6 * 3_600);

        let mut backoff = RetryBackoff::default();
        backoff.hold_for(now, hold);
        let auto_retry =
            backoff.on_failure(now + Duration::from_secs(10), BackoffSignal::Transient, 0.5);
        assert!(auto_retry.is_none());
        assert_eq!(backoff.blocked_until(), Some(now + hold));

        let mut scope_retry = LiveScopeRetry::default();
        scope_retry.hold_for(now, hold);
        let inline = scope_retry.on_failure(
            now + Duration::from_secs(10),
            Some(BackoffSignal::Transient),
        );
        assert!(inline.is_none());
        assert!(!scope_retry.due(now + hold - Duration::from_secs(1)));
        assert!(scope_retry.due(now + hold));
    }

    #[test]
    fn until_next_utc_day_handles_extremes_without_overflow() {
        const DAY_MS: i64 = 24 * 60 * 60 * 1000;
        assert_eq!(until_next_utc_day(0), Duration::from_secs(24 * 3_600));
        assert_eq!(
            until_next_utc_day(3 * DAY_MS),
            Duration::from_secs(24 * 3_600)
        );
        assert_eq!(until_next_utc_day(3 * DAY_MS - 1), Duration::from_millis(1));
        assert!(until_next_utc_day(i64::MAX) <= Duration::from_secs(24 * 3_600));
    }

    #[test]
    fn lag_plan_keeps_up_to_sixteen_unique_sessions_before_falling_back() {
        let mut plan = LagPlan::default();
        let sessions: Vec<_> = (0..LAG_MAX_NAMED_SESSIONS)
            .map(|_| vibex_core::VibexSessionId::new())
            .collect();
        let other = vibex_core::VibexSessionId::new();
        for sid in &sessions {
            plan.absorb(
                BackendEventStream::Timeline,
                &named_timeline_lag(sid),
                false,
            );
        }
        // Duplicate of an already-recorded session does not flip to unnamed.
        plan.absorb(
            BackendEventStream::Timeline,
            &named_timeline_lag(&sessions[0]),
            false,
        );
        assert_eq!(
            plan.timeline_target(Some(sessions[0].as_str())),
            Some(sessions[0].as_str())
        );
        assert_eq!(plan.timeline_target(Some(other.as_str())), None);

        // The 17th distinct session flips to unnamed fallback.
        let extra = vibex_core::VibexSessionId::new();
        plan.absorb(
            BackendEventStream::Timeline,
            &named_timeline_lag(&extra),
            false,
        );
        assert_eq!(
            plan.timeline_target(Some(other.as_str())),
            Some(other.as_str())
        );
    }

    #[test]
    fn jitter_is_in_unit_range() {
        for _ in 0..100 {
            let value = clock_jitter();
            assert!((0.0..1.0).contains(&value), "{value}");
        }
    }
}
