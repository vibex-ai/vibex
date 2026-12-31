use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::broadcast;
use tokio::time::sleep;
use vibex_core::{
    AgentSessionRuntimeSelectionState, AgentSessionState, GetMessageSubmissionRequest,
    MessageSubmissionId, MessageSubmissionLiveEvent, MessageSubmissionState,
    MessageSubmissionStatus, PendingMessageSubmission, RuntimeLeaseRole,
    RuntimeSelectionActionableError, RuntimeSelectionInteraction, RuntimeSwitchId,
    RuntimeSwitchPolicy, RuntimeSwitchStatus, SendAgentMessageRequest, SessionRuntimeSelection,
    SessionRuntimeSelectionStatus, SetDesiredAgentSessionRuntimeRequest,
    SwitchAgentSessionRuntimeRequest, SwitchAgentSessionRuntimeResponse, TimelineItem,
    TimelinePayload, VibexError, VibexResult, VibexSessionId, unix_timestamp_ms,
};
use vibex_db::{
    DbConnection, DbConnectionPool, MessageSubmissionRecord, MessageSubmissionRepository,
    PooledDbConnection, RuntimeSwitchRepository, SessionRepository, TimelineRepository,
    apply_migrations, open_database,
};

use crate::manager::AgentManager;
use crate::runtime_lifecycle::{RuntimeLeaseGuard, RuntimeLifecycleService};
use crate::runtime_selection::RuntimeSelectionService;
use crate::{
    RuntimeLogContext, RuntimeLogLevel, RuntimeMetricName, RuntimeMetricResult,
    RuntimeObservability,
};

pub const DEFAULT_MESSAGE_SUBMISSION_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long a waiter for a submission's terminal state blocks on the progress
/// signal before it re-reads the record anyway.
///
/// Status changes made by this process wake the waiter immediately; a slow
/// fallback is only there for another process writing the same database
/// (a headless server next to the desktop app) and for lost wake-ups.
pub const DEFAULT_MESSAGE_SUBMISSION_FALLBACK_POLL_INTERVAL: Duration = Duration::from_secs(1);

const AMBIGUOUS_PROMPT_ERROR_DETAIL: &str =
    "prompt dispatch began, but no durable provider result was recorded";
const PRE_DISPATCH_ERROR_DETAIL: &str = "message submission could not be prepared for dispatch";
const RUNTIME_PREPARATION_ERROR_DETAIL: &str = "required runtime could not be prepared";
const TERMINAL_PROVIDER_ERROR_DETAIL: &str =
    "the provider completed the turn with a recoverable failure";
/// Consecutive transient local-storage failures tolerated while driving one
/// queued submission. Lock contention clears in milliseconds, so this budget
/// only exists to stop a permanently locked database from spinning forever.
const MAX_TRANSIENT_DRIVE_FAILURES: usize = 24;

enum PersistedDispatchResult {
    Completed(Vec<TimelineItem>),
    Failed {
        error_code: String,
        items: Vec<TimelineItem>,
    },
    NotPersisted,
    Ambiguous,
}

#[derive(Debug, Clone)]
pub struct MessageSubmissionCoordinatorConfig {
    pub poll_interval: Duration,
    /// Interval of the last-resort re-read while waiting for a terminal state.
    pub fallback_poll_interval: Duration,
}

impl Default for MessageSubmissionCoordinatorConfig {
    fn default() -> Self {
        Self {
            poll_interval: DEFAULT_MESSAGE_SUBMISSION_POLL_INTERVAL,
            fallback_poll_interval: DEFAULT_MESSAGE_SUBMISSION_FALLBACK_POLL_INTERVAL,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageSubmissionReconcileReport {
    pub resumed_sessions: usize,
    pub completed: usize,
    pub ambiguous: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceUserMessageRequest {
    pub user_sequence: i64,
    pub expected_end_sequence: i64,
    pub message: SendAgentMessageRequest,
}

#[async_trait]
pub trait MessageRuntimeSelection: Send + Sync {
    fn get_selection_state(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<AgentSessionRuntimeSelectionState>;

    async fn resolve_desired_runtime(
        &self,
        session_id: &VibexSessionId,
        desired: &SessionRuntimeSelection,
    ) -> VibexResult<SessionRuntimeSelection>;

    async fn set_desired_runtime(
        &self,
        request: SetDesiredAgentSessionRuntimeRequest,
    ) -> VibexResult<AgentSessionRuntimeSelectionState>;

    async fn force_fresh_runtime(
        &self,
        session_id: &VibexSessionId,
        idempotency_key: String,
        target: SessionRuntimeSelection,
    ) -> VibexResult<SwitchAgentSessionRuntimeResponse>;

    /// Materializes the first runtime selection for a logical session that
    /// predates runtime selection state (imported history). Used by queued
    /// messages so sending works before the user touches the runtime menu.
    async fn initialize_session_runtime(
        &self,
        session_id: &VibexSessionId,
        desired: SessionRuntimeSelection,
    ) -> VibexResult<()>;
}

#[async_trait]
impl MessageRuntimeSelection for RuntimeSelectionService {
    fn get_selection_state(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        RuntimeSelectionService::get_selection_state(self, session_id)
    }

    async fn resolve_desired_runtime(
        &self,
        session_id: &VibexSessionId,
        desired: &SessionRuntimeSelection,
    ) -> VibexResult<SessionRuntimeSelection> {
        RuntimeSelectionService::resolve_desired_runtime(self, session_id, desired).await
    }

    async fn set_desired_runtime(
        &self,
        request: SetDesiredAgentSessionRuntimeRequest,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        RuntimeSelectionService::set_desired_runtime(self, request).await
    }

    async fn force_fresh_runtime(
        &self,
        session_id: &VibexSessionId,
        idempotency_key: String,
        target: SessionRuntimeSelection,
    ) -> VibexResult<SwitchAgentSessionRuntimeResponse> {
        let state = RuntimeSelectionService::get_selection_state(self, session_id)?;
        RuntimeSelectionService::switch_runtime(
            self,
            SwitchAgentSessionRuntimeRequest {
                session_id: session_id.clone(),
                idempotency_key,
                expected_revision: state.session_revision,
                target,
                target_adapter_id: None,
                policy: RuntimeSwitchPolicy::ForceFreshSession,
                active_work_policy: self.seamless_active_work_policy(),
            },
        )
        .await
    }

    async fn initialize_session_runtime(
        &self,
        session_id: &VibexSessionId,
        desired: SessionRuntimeSelection,
    ) -> VibexResult<()> {
        // Deferred initialization lets the queued message poll on the
        // resulting `Preparing` state; the switch watcher commits it.
        RuntimeSelectionService::initialize_new_session_deferred(
            self, session_id, desired, None, None,
        )
        .await?;
        Ok(())
    }
}

#[async_trait]
pub trait MessageDispatchExecutor: Send + Sync {
    async fn dispatch_message(
        &self,
        submission_id: MessageSubmissionId,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>>;

    /// Auto-dismisses any blocking UI surfaces waiting for user input on the
    /// session before a new human message is enqueued.
    fn dismiss_waiting_ui_surfaces(&self, _session_id: &VibexSessionId, _reason: &str) {}

    /// Returns whether a live turn (such as `continue_turn` or a direct
    /// prompt outside this queue) is currently active on `session_id`.
    fn has_blocking_active_turn(&self, _session_id: &VibexSessionId) -> bool {
        false
    }

    /// Waits up to `max_wait` for any blocking active turn on `session_id` to
    /// settle. Returns `true` once no active turn is in flight.
    async fn wait_for_blocking_active_turn(
        &self,
        _session_id: &VibexSessionId,
        _max_wait: Duration,
    ) -> bool {
        true
    }
}

#[async_trait]
impl MessageDispatchExecutor for AgentManager {
    async fn dispatch_message(
        &self,
        submission_id: MessageSubmissionId,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        self.dispatch_message_direct(Some(submission_id), request)
            .await
    }

    fn dismiss_waiting_ui_surfaces(&self, session_id: &VibexSessionId, reason: &str) {
        let _ = self.dismiss_waiting_ui_surfaces_for_session(session_id, reason);
    }

    fn has_blocking_active_turn(&self, session_id: &VibexSessionId) -> bool {
        self.session_turn_in_flight(session_id)
    }

    async fn wait_for_blocking_active_turn(
        &self,
        session_id: &VibexSessionId,
        max_wait: Duration,
    ) -> bool {
        self.wait_for_active_turn_to_settle(session_id, max_wait)
            .await
    }
}

pub fn manager_message_dispatcher(
    manager: &Arc<AgentManager>,
) -> Weak<dyn MessageDispatchExecutor> {
    let executor: Arc<dyn MessageDispatchExecutor> = manager.clone();
    Arc::downgrade(&executor)
}

pub struct MessageSubmissionCoordinator {
    db_path: PathBuf,
    db_pool: DbConnectionPool,
    runtime_selection: Arc<dyn MessageRuntimeSelection>,
    dispatcher: Weak<dyn MessageDispatchExecutor>,
    config: MessageSubmissionCoordinatorConfig,
    observability: Arc<RuntimeObservability>,
    watched_sessions: Mutex<HashSet<VibexSessionId>>,
    dispatch_gates: Mutex<std::collections::HashMap<VibexSessionId, Weak<tokio::sync::Mutex<()>>>>,
    runtime_lifecycle: Mutex<Option<Arc<RuntimeLifecycleService>>>,
    /// Wakes waiters parked on a submission whose status just moved. Waiting on
    /// this instead of re-reading the record every 25 ms turns a whole turn of
    /// "Agent is thinking" into one wake-up per state transition.
    progress: tokio::sync::Notify,
    /// Timeline items durably persisted for an in-flight `AboutToPrompt`
    /// submission once its turn has been admitted (before the provider turn
    /// completes). Cleared as soon as `dispatch` finishes and terminalizes the
    /// submission row.
    dispatched_prompts: Mutex<HashMap<MessageSubmissionId, Vec<TimelineItem>>>,
    /// Head pre-dispatch submissions already announced via
    /// `MessageSubmissionLiveEvent::Queued`, mapped to the timestamp at which
    /// they became active head submissions (so queued follow-ups start their
    /// live elapsed timer at promotion rather than queue enqueue time).
    announced_pending_submissions: Mutex<HashMap<MessageSubmissionId, i64>>,
    events: broadcast::Sender<MessageSubmissionLiveEvent>,
}

struct WatchedSessionGuard {
    coordinator: Arc<MessageSubmissionCoordinator>,
    session_id: VibexSessionId,
    armed: bool,
}

impl WatchedSessionGuard {
    fn new(coordinator: Arc<MessageSubmissionCoordinator>, session_id: VibexSessionId) -> Self {
        Self {
            coordinator,
            session_id,
            armed: true,
        }
    }

    fn finish(&mut self) {
        if self.armed {
            self.armed = false;
            self.coordinator.finish_session_worker(&self.session_id);
        }
    }
}

impl Drop for WatchedSessionGuard {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            self.coordinator.finish_session_worker(&self.session_id);
        }
    }
}

impl MessageSubmissionCoordinator {
    pub fn new(
        db_path: impl Into<PathBuf>,
        runtime_selection: Arc<dyn MessageRuntimeSelection>,
        dispatcher: Weak<dyn MessageDispatchExecutor>,
        config: MessageSubmissionCoordinatorConfig,
    ) -> VibexResult<Self> {
        Self::new_with_observability(
            db_path,
            runtime_selection,
            dispatcher,
            config,
            Arc::new(RuntimeObservability::new()),
        )
    }

    pub fn new_with_observability(
        db_path: impl Into<PathBuf>,
        runtime_selection: Arc<dyn MessageRuntimeSelection>,
        dispatcher: Weak<dyn MessageDispatchExecutor>,
        config: MessageSubmissionCoordinatorConfig,
        observability: Arc<RuntimeObservability>,
    ) -> VibexResult<Self> {
        if config.poll_interval.is_zero() || config.fallback_poll_interval.is_zero() {
            return Err(VibexError::validation(
                "message_submission_config_invalid",
                "message submission poll interval must be positive",
            ));
        }
        let db_path = db_path.into();
        let mut conn = open_database(&db_path)?;
        apply_migrations(&mut conn)?;
        drop(conn);
        let db_pool = DbConnectionPool::new(&db_path);
        let (events, _) = broadcast::channel(256);
        Ok(Self {
            db_path,
            db_pool,
            runtime_selection,
            dispatcher,
            config,
            observability,
            watched_sessions: Mutex::new(HashSet::new()),
            dispatch_gates: Mutex::new(HashMap::new()),
            runtime_lifecycle: Mutex::new(None),
            progress: tokio::sync::Notify::new(),
            dispatched_prompts: Mutex::new(HashMap::new()),
            announced_pending_submissions: Mutex::new(HashMap::new()),
            events,
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<MessageSubmissionLiveEvent> {
        self.events.subscribe()
    }

    fn is_head_pre_dispatch_submission(
        conn: &DbConnection,
        record: &MessageSubmissionRecord,
    ) -> VibexResult<bool> {
        if !matches!(
            record.status,
            MessageSubmissionStatus::AwaitingRuntime | MessageSubmissionStatus::ReadyToDispatch
        ) {
            return Ok(false);
        }
        if MessageSubmissionRepository::get_head_non_terminal(conn, &record.session_id)?
            .is_none_or(|head| head.submission_id != record.submission_id)
        {
            return Ok(false);
        }
        Ok(SessionRepository::get(conn, &record.session_id)?
            .is_none_or(|session| session.state != AgentSessionState::Running))
    }

    fn announce_head_pending_submission_if_needed(&self, record: &MessageSubmissionRecord) {
        if !matches!(
            record.status,
            MessageSubmissionStatus::AwaitingRuntime | MessageSubmissionStatus::ReadyToDispatch
        ) {
            return;
        }
        if self
            .announced_pending_submissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&record.submission_id)
        {
            return;
        }
        let Ok(conn) = self.open_connection() else {
            return;
        };
        if !Self::is_head_pre_dispatch_submission(&conn, record).unwrap_or(false) {
            return;
        }
        let Ok(Some(payload)) =
            MessageSubmissionRepository::get_payload(&conn, &record.submission_id)
        else {
            return;
        };
        let Ok(after_sequence) = TimelineRepository::latest_sequence(&conn, &record.session_id)
        else {
            return;
        };
        let announced_at_ms = unix_timestamp_ms().max(record.created_at_ms);
        {
            let mut announced = self
                .announced_pending_submissions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if announced.contains_key(&record.submission_id) {
                return;
            }
            announced.insert(record.submission_id.clone(), announced_at_ms);
        }
        let _ = self.events.send(MessageSubmissionLiveEvent::Queued(
            PendingMessageSubmission {
                submission_id: record.submission_id.clone(),
                session_id: record.session_id.clone(),
                message_idempotency_key: record.message_idempotency_key.clone(),
                after_sequence,
                submitted_at_ms: announced_at_ms,
                text: payload.request.text,
                attachments: payload.request.attachments,
                mentions: payload.request.mentions,
                provenance: payload.request.provenance,
            },
        ));
    }

    /// Returns durable pre-dispatch submissions that are currently at the head
    /// of an idle/initializing session and waiting for runtime materialization
    /// or dispatch admission.
    ///
    /// Only the head non-terminal submission per session is considered, and
    /// only while it is in `AwaitingRuntime` or `ReadyToDispatch` and the
    /// session is not already `Running`: queued follow-up turns behind an
    /// active turn (`queuePosition >= 2`) must not project prematurely as active
    /// timeline turns, and once a submission enters `AboutToPrompt`,
    /// `AgentManager` writes the authoritative `UserMessage` row before calling
    /// ACP so callers read the real timeline row instead.
    pub fn list_pending_submissions(&self) -> VibexResult<Vec<PendingMessageSubmission>> {
        let conn = self.open_connection()?;
        let records = MessageSubmissionRepository::list_non_terminal(&conn)?;
        let active_ids: HashSet<MessageSubmissionId> = records
            .iter()
            .map(|record| record.submission_id.clone())
            .collect();
        let announced_timestamps: HashMap<MessageSubmissionId, i64> = {
            let mut announced = self
                .announced_pending_submissions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            announced.retain(|submission_id, _| active_ids.contains(submission_id));
            announced.clone()
        };
        let mut seen_sessions = HashSet::new();
        let mut pending = Vec::new();
        for record in records {
            if !seen_sessions.insert(record.session_id.clone()) {
                continue;
            }
            if !matches!(
                record.status,
                MessageSubmissionStatus::AwaitingRuntime | MessageSubmissionStatus::ReadyToDispatch
            ) {
                continue;
            }
            if SessionRepository::get(&conn, &record.session_id)?
                .is_some_and(|session| session.state == AgentSessionState::Running)
            {
                continue;
            }
            let Some(payload) =
                MessageSubmissionRepository::get_payload(&conn, &record.submission_id)?
            else {
                continue;
            };
            let after_sequence = TimelineRepository::latest_sequence(&conn, &record.session_id)?;
            let submitted_at_ms = announced_timestamps
                .get(&record.submission_id)
                .copied()
                .unwrap_or(record.created_at_ms);
            pending.push(PendingMessageSubmission {
                submission_id: record.submission_id,
                session_id: record.session_id,
                message_idempotency_key: record.message_idempotency_key,
                after_sequence,
                submitted_at_ms,
                text: payload.request.text,
                attachments: payload.request.attachments,
                mentions: payload.request.mentions,
                provenance: payload.request.provenance,
            });
        }
        Ok(pending)
    }

    pub fn install_runtime_lifecycle(
        &self,
        lifecycle: Arc<RuntimeLifecycleService>,
    ) -> VibexResult<()> {
        self.runtime_lifecycle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(lifecycle);
        Ok(())
    }

    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    /// Holds the next dispatch while a scoped interrupt checks its target.
    /// It never waits for the current provider turn to finish.
    pub async fn pause_session_dispatch(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<tokio::sync::OwnedMutexGuard<()>> {
        let gate = {
            let mut gates = self
                .dispatch_gates
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            gates.retain(|_, gate| gate.strong_count() > 0);
            if let Some(gate) = gates.get(session_id).and_then(Weak::upgrade) {
                gate
            } else {
                let gate = Arc::new(tokio::sync::Mutex::new(()));
                gates.insert(session_id.clone(), Arc::downgrade(&gate));
                gate
            }
        };
        Ok(gate.lock_owned().await)
    }

    pub async fn submit(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        let submission_id = self.prepare_submission(request)?;
        self.wait_for_submission(&submission_id).await
    }

    pub async fn submit_with_policy(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
        required_runtime_policy: RuntimeSwitchPolicy,
    ) -> VibexResult<Vec<TimelineItem>> {
        let submission_id =
            self.prepare_submission_with_policy(request, required_runtime_policy)?;
        self.wait_for_submission(&submission_id).await
    }

    /// Submits a message and returns as soon as the turn is durably admitted
    /// (its `UserMessage` item is persisted and the provider turn has started)
    /// or the submission reaches a terminal state (such as a pre-dispatch
    /// validation, authorization, or runtime startup error).
    ///
    /// Remote RPC callers use this instead of `submit` so long-running Agent
    /// turns do not pin an RPC past its transport deadline while live timeline
    /// events continue streaming over the session subscription.
    pub async fn submit_until_dispatched(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        let submission_id = self.prepare_submission(request)?;
        self.wait_until_dispatched(&submission_id).await
    }

    /// Persists a message before its worker is allowed to dispatch it. Callers
    /// that expose an optimistic turn can use this as the cancellation fence,
    /// then start the worker with `wait_for_submission`.
    pub fn prepare_submission(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
    ) -> VibexResult<MessageSubmissionId> {
        self.prepare_submission_inner(request, RuntimeSwitchPolicy::Automatic, None, false)
    }

    /// Persists a prioritized message ahead of any currently queued non-terminal
    /// submissions for the same session.
    pub fn prepare_prioritized_submission(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
    ) -> VibexResult<MessageSubmissionId> {
        self.prepare_submission_inner(request, RuntimeSwitchPolicy::Automatic, None, true)
    }

    /// Persists a message with an explicit runtime switch policy before its
    /// worker is allowed to dispatch it.
    pub fn prepare_submission_with_policy(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
        required_runtime_policy: RuntimeSwitchPolicy,
    ) -> VibexResult<MessageSubmissionId> {
        self.prepare_submission_inner(request, required_runtime_policy, None, false)
    }

    /// Persists explicitly selected human mentions and their read grants in
    /// the enqueue transaction. Replaying an existing submission cannot undo
    /// a subsequent revocation.
    pub fn prepare_submission_with_mentions(
        self: &Arc<Self>,
        mut request: SendAgentMessageRequest,
        mentions: Vec<vibex_core::VibexUseMention>,
        granted_by: &str,
    ) -> VibexResult<MessageSubmissionId> {
        request.mentions = mentions;
        if !(granted_by.starts_with("operator:")
            && matches!(
                request.provenance,
                vibex_core::MessageProvenance::OperatorInput { .. }
            ))
        {
            request.provenance = vibex_core::MessageProvenance::HumanInput;
        }
        self.prepare_submission_inner(
            request,
            RuntimeSwitchPolicy::Automatic,
            Some(granted_by),
            false,
        )
    }

    fn prepare_submission_inner(
        self: &Arc<Self>,
        mut request: SendAgentMessageRequest,
        required_runtime_policy: RuntimeSwitchPolicy,
        granted_by: Option<&str>,
        prioritized: bool,
    ) -> VibexResult<MessageSubmissionId> {
        request.message_idempotency_key = request.message_idempotency_key.trim().to_string();
        if request.text.trim().is_empty() && request.attachments.is_empty() {
            return Err(VibexError::validation(
                "empty_agent_message",
                "Agent message text or attachments must not be empty",
            ));
        }
        if request.reasoning_effort != request.desired_runtime.reasoning_effort {
            return Err(VibexError::validation(
                "message_submission_runtime_config_mismatch",
                "message reasoning effort must match the desired runtime selection",
            ));
        }

        if let Some(dispatcher) = self.dispatcher.upgrade() {
            dispatcher.dismiss_waiting_ui_surfaces(&request.session_id, "user_sent_message");
        }

        let proposed_id = MessageSubmissionId::new();
        let (record, after_sequence, is_head_pre_dispatch) = {
            let mut conn = self.open_connection()?;
            let after_sequence = TimelineRepository::latest_sequence(&conn, &request.session_id)?;
            let record = match granted_by {
                Some(granted_by) => MessageSubmissionRepository::enqueue_with_mentions(
                    &mut conn,
                    proposed_id.clone(),
                    &request,
                    granted_by,
                )?,
                None if prioritized => {
                    MessageSubmissionRepository::enqueue_prioritized_with_policy(
                        &mut conn,
                        proposed_id.clone(),
                        &request,
                        required_runtime_policy,
                    )?
                }
                None => MessageSubmissionRepository::enqueue_with_policy(
                    &mut conn,
                    proposed_id.clone(),
                    &request,
                    required_runtime_policy,
                )?,
            };
            let is_head_pre_dispatch = record.submission_id == proposed_id
                && Self::is_head_pre_dispatch_submission(&conn, &record)?;
            (record, after_sequence, is_head_pre_dispatch)
        };
        if record.submission_id != proposed_id {
            self.observability.increment(
                RuntimeMetricName::DuplicateSubmissionPrevented,
                None,
                RuntimeMetricResult::Prevented,
            );
            RuntimeLogContext::new("message_submission_enqueue")
                .with_logical_session_id(&record.session_id)
                .emit(
                    RuntimeLogLevel::Info,
                    "runtime_duplicate_submission_prevented",
                    RuntimeMetricResult::Prevented,
                    None,
                    None,
                );
        } else if is_head_pre_dispatch {
            let should_announce = {
                let mut announced = self
                    .announced_pending_submissions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if announced.contains_key(&record.submission_id) {
                    false
                } else {
                    announced.insert(record.submission_id.clone(), record.created_at_ms);
                    true
                }
            };
            if should_announce {
                let _ = self.events.send(MessageSubmissionLiveEvent::Queued(
                    PendingMessageSubmission {
                        submission_id: record.submission_id.clone(),
                        session_id: record.session_id.clone(),
                        message_idempotency_key: record.message_idempotency_key.clone(),
                        after_sequence,
                        submitted_at_ms: record.created_at_ms,
                        text: request.text,
                        attachments: request.attachments,
                        mentions: request.mentions,
                        provenance: request.provenance,
                    },
                ));
            }
        }
        Ok(record.submission_id)
    }

    /// Persists a message and starts its worker without waiting for the turn.
    ///
    /// A caller that only needs the prompt accepted — a chat transport whose
    /// reader must stay free to press `/stop` — uses this instead of `submit`.
    /// The turn's outcome still reaches it through the timeline broadcast.
    pub fn submit_in_background(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
    ) -> VibexResult<MessageSubmissionId> {
        let submission_id = self.prepare_submission(request)?;
        let record = self.required_submission(&submission_id)?;
        self.start_session_worker(record.session_id)?;
        Ok(submission_id)
    }

    pub fn submit_in_background_with_mentions(
        self: &Arc<Self>,
        request: SendAgentMessageRequest,
        mentions: Vec<vibex_core::VibexUseMention>,
        granted_by: &str,
    ) -> VibexResult<MessageSubmissionId> {
        let submission_id = self.prepare_submission_with_mentions(request, mentions, granted_by)?;
        let record = self.required_submission(&submission_id)?;
        self.start_session_worker(record.session_id)?;
        Ok(submission_id)
    }

    pub fn get_submission_by_id(
        &self,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<MessageSubmissionState> {
        Ok(self.required_submission(submission_id)?.state())
    }

    pub async fn wait_for_submission(
        self: &Arc<Self>,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<Vec<TimelineItem>> {
        let record = self.required_submission(submission_id)?;
        self.start_session_worker(record.session_id)?;
        self.wait_for_terminal(submission_id).await
    }

    /// Waits until `submission_id` has persisted its user boundary and started
    /// executing (returning the persisted items) or reached a terminal state.
    pub async fn wait_until_dispatched(
        self: &Arc<Self>,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<Vec<TimelineItem>> {
        let record = self.required_submission(submission_id)?;
        self.start_session_worker(record.session_id)?;
        self.wait_for_dispatched_or_terminal(submission_id).await
    }

    pub(crate) fn notify_prompt_persisted(
        &self,
        submission_id: &MessageSubmissionId,
        items: Vec<TimelineItem>,
    ) {
        self.dispatched_prompts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(submission_id.clone(), items);
        self.publish_progress();
    }

    pub async fn replace_user_message(
        self: &Arc<Self>,
        request: ReplaceUserMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        let submission_id = self.prepare_replace_user_message_inner(request, None)?;
        self.wait_for_terminal(&submission_id).await
    }

    pub async fn replace_user_message_with_mentions(
        self: &Arc<Self>,
        request: ReplaceUserMessageRequest,
        granted_by: &str,
    ) -> VibexResult<Vec<TimelineItem>> {
        let prompt_context = vibex_core::vibex_use_route_note(&request.message.mentions);
        self.replace_user_message_with_prompt_context(request, granted_by, prompt_context)
            .await
    }

    pub async fn replace_user_message_with_mentions_until_dispatched(
        self: &Arc<Self>,
        request: ReplaceUserMessageRequest,
        granted_by: &str,
    ) -> VibexResult<Vec<TimelineItem>> {
        let prompt_context = vibex_core::vibex_use_route_note(&request.message.mentions);
        self.replace_user_message_with_prompt_context_until_dispatched(
            request,
            granted_by,
            prompt_context,
        )
        .await
    }

    /// Replaces a human message with provider-only context the runtime built
    /// from its typed mentions (the route note plus any referenced-session
    /// digests). Whatever context the client sent is discarded: only the
    /// runtime's own construction reaches the provider.
    pub async fn replace_user_message_with_prompt_context(
        self: &Arc<Self>,
        mut request: ReplaceUserMessageRequest,
        granted_by: &str,
        prompt_context: Option<String>,
    ) -> VibexResult<Vec<TimelineItem>> {
        request.message.provenance = vibex_core::MessageProvenance::HumanInput;
        request.message.prompt_context = prompt_context;
        let submission_id = self.prepare_replace_user_message_inner(request, Some(granted_by))?;
        self.wait_for_terminal(&submission_id).await
    }

    /// Replaces a human message and returns once the replacement turn is
    /// durably admitted (or fails pre-dispatch validation/runtime checks).
    pub async fn replace_user_message_with_prompt_context_until_dispatched(
        self: &Arc<Self>,
        mut request: ReplaceUserMessageRequest,
        granted_by: &str,
        prompt_context: Option<String>,
    ) -> VibexResult<Vec<TimelineItem>> {
        request.message.provenance = vibex_core::MessageProvenance::HumanInput;
        request.message.prompt_context = prompt_context;
        let submission_id = self.prepare_replace_user_message_inner(request, Some(granted_by))?;
        self.wait_for_dispatched_or_terminal(&submission_id).await
    }

    fn prepare_replace_user_message_inner(
        self: &Arc<Self>,
        mut request: ReplaceUserMessageRequest,
        granted_by: Option<&str>,
    ) -> VibexResult<MessageSubmissionId> {
        request.message.message_idempotency_key =
            request.message.message_idempotency_key.trim().to_string();
        if request.message.text.trim().is_empty() && request.message.attachments.is_empty() {
            return Err(VibexError::validation(
                "empty_agent_message",
                "Agent message text or attachments must not be empty",
            ));
        }
        if request.message.reasoning_effort != request.message.desired_runtime.reasoning_effort {
            return Err(VibexError::validation(
                "message_submission_runtime_config_mismatch",
                "message reasoning effort must match the desired runtime selection",
            ));
        }

        let proposed_id = MessageSubmissionId::new();
        let record = {
            let mut conn = self.open_connection()?;
            match granted_by {
                Some(granted_by) => {
                    MessageSubmissionRepository::replace_latest_user_message_with_mentions(
                        &mut conn,
                        proposed_id.clone(),
                        &request.message,
                        request.user_sequence,
                        request.expected_end_sequence,
                        granted_by,
                    )?
                }
                None => MessageSubmissionRepository::replace_latest_user_message(
                    &mut conn,
                    proposed_id.clone(),
                    &request.message,
                    request.user_sequence,
                    request.expected_end_sequence,
                )?,
            }
        };
        if record.submission_id != proposed_id {
            self.observability.increment(
                RuntimeMetricName::DuplicateSubmissionPrevented,
                None,
                RuntimeMetricResult::Prevented,
            );
        }
        self.start_session_worker(record.session_id.clone())?;
        Ok(record.submission_id)
    }

    pub fn get_submission(
        &self,
        request: &GetMessageSubmissionRequest,
    ) -> VibexResult<MessageSubmissionState> {
        let conn = self.open_connection()?;
        MessageSubmissionRepository::get_by_key(
            &conn,
            &request.session_id,
            request.message_idempotency_key.trim(),
        )?
        .map(|record| record.state())
        .ok_or_else(|| {
            VibexError::validation(
                "message_submission_not_found",
                "message submission was not found",
            )
        })
    }

    pub fn reconcile_on_startup(self: &Arc<Self>) -> VibexResult<MessageSubmissionReconcileReport> {
        let records = {
            let conn = self.open_connection()?;
            MessageSubmissionRepository::list_non_terminal(&conn)?
        };
        let mut report = MessageSubmissionReconcileReport::default();
        let mut sessions = HashSet::new();
        for record in records {
            sessions.insert(record.session_id.clone());
            match record.status {
                MessageSubmissionStatus::AboutToPrompt => {
                    let conn = self.open_connection()?;
                    if record.result_first_sequence.is_some()
                        && record.result_last_sequence.is_some()
                        && record.user_message_timeline_item_id.is_some()
                    {
                        MessageSubmissionRepository::advance_status(
                            &conn,
                            &record.submission_id,
                            MessageSubmissionStatus::AboutToPrompt,
                            MessageSubmissionStatus::Dispatched,
                        )?;
                        MessageSubmissionRepository::advance_status(
                            &conn,
                            &record.submission_id,
                            MessageSubmissionStatus::Dispatched,
                            MessageSubmissionStatus::Completed,
                        )?;
                        report.completed += 1;
                    } else {
                        MessageSubmissionRepository::mark_ambiguous(
                            &conn,
                            &record.submission_id,
                            Some("application restarted after prompt dispatch began"),
                        )?;
                        self.record_ambiguous(&record);
                        report.ambiguous += 1;
                    }
                }
                MessageSubmissionStatus::Dispatched => {
                    let conn = self.open_connection()?;
                    MessageSubmissionRepository::advance_status(
                        &conn,
                        &record.submission_id,
                        MessageSubmissionStatus::Dispatched,
                        MessageSubmissionStatus::Completed,
                    )?;
                    report.completed += 1;
                }
                MessageSubmissionStatus::AwaitingRuntime
                | MessageSubmissionStatus::ReadyToDispatch => {}
                MessageSubmissionStatus::Completed
                | MessageSubmissionStatus::Failed
                | MessageSubmissionStatus::Cancelled
                | MessageSubmissionStatus::AmbiguousPromptDispatch => unreachable!(),
            }
        }
        for session_id in sessions {
            if self.has_non_terminal(&session_id)? {
                self.start_session_worker(session_id)?;
                report.resumed_sessions += 1;
            }
        }
        Ok(report)
    }

    fn start_session_worker(self: &Arc<Self>, session_id: VibexSessionId) -> VibexResult<()> {
        let guard = {
            let mut watched = self
                .watched_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !watched.insert(session_id.clone()) {
                return Ok(());
            }
            WatchedSessionGuard::new(self.clone(), session_id.clone())
        };
        let coordinator = self.clone();
        tokio::spawn(async move {
            coordinator.drain_session(session_id, guard).await;
        });
        Ok(())
    }

    async fn drain_session(
        self: Arc<Self>,
        session_id: VibexSessionId,
        mut guard: WatchedSessionGuard,
    ) {
        // A step can lose a race with any other local writer (the startup
        // bootstrap probes and discovery refreshes write while the first
        // message of the session is being prepared). Those failures are
        // transient: the submission stays queued and the step is retried
        // instead of being terminalized as "message not sent".
        let mut transient_failures = 0usize;
        loop {
            let record = match self.head_non_terminal(&session_id) {
                Ok(Some(record)) => record,
                Ok(None) => {
                    guard.finish();
                    // An enqueue can arrive after the empty read but before
                    // the registry entry is removed. Recheck after releasing
                    // ownership so that request cannot lose its wake-up.
                    if matches!(self.head_non_terminal(&session_id), Ok(Some(_))) {
                        let _ = self.start_session_worker(session_id.clone());
                    }
                    return;
                }
                Err(_) => {
                    sleep(self.config.poll_interval).await;
                    continue;
                }
            };
            self.announce_head_pending_submission_if_needed(&record);
            match self.drive_submission(&record).await {
                Ok(()) => {
                    transient_failures = 0;
                }
                Err(error)
                    if crate::storage_retry::is_transient_storage_error(&error)
                        && transient_failures < MAX_TRANSIENT_DRIVE_FAILURES =>
                {
                    transient_failures += 1;
                    // The submission stays queued, so this is a warning rather
                    // than a terminal outcome the user has to act on.
                    RuntimeLogContext::new("message_submission_retry")
                        .with_logical_session_id(&record.session_id)
                        .emit(
                            RuntimeLogLevel::Warn,
                            "runtime_message_submission_transient_retry",
                            RuntimeMetricResult::Failure,
                            Some(error.code.as_str()),
                            None,
                        );
                    sleep(crate::storage_retry::transient_storage_retry_delay(
                        transient_failures,
                    ))
                    .await;
                }
                Err(error) => {
                    self.terminalize_drive_error(&record.submission_id, &error);
                }
            }
            if let Ok(updated) = self.required_submission(&record.submission_id)
                && updated.status.is_terminal()
            {
                self.announced_pending_submissions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&updated.submission_id);
                let _ = self.events.send(MessageSubmissionLiveEvent::Settled {
                    submission_id: updated.submission_id,
                    session_id: updated.session_id,
                    message_idempotency_key: updated.message_idempotency_key,
                    status: updated.status,
                });
            }
            self.publish_progress();
        }
    }

    async fn drive_submission(&self, record: &MessageSubmissionRecord) -> VibexResult<()> {
        match record.status {
            MessageSubmissionStatus::AwaitingRuntime => self.await_runtime(record).await,
            MessageSubmissionStatus::ReadyToDispatch => self.dispatch(record).await,
            MessageSubmissionStatus::AboutToPrompt => {
                let conn = self.open_connection()?;
                MessageSubmissionRepository::mark_ambiguous(
                    &conn,
                    &record.submission_id,
                    Some("prompt dispatch result is not durably known"),
                )?;
                self.record_ambiguous(record);
                Ok(())
            }
            MessageSubmissionStatus::Dispatched => {
                let conn = self.open_connection()?;
                MessageSubmissionRepository::advance_status(
                    &conn,
                    &record.submission_id,
                    MessageSubmissionStatus::Dispatched,
                    MessageSubmissionStatus::Completed,
                )
            }
            MessageSubmissionStatus::Completed
            | MessageSubmissionStatus::Failed
            | MessageSubmissionStatus::Cancelled
            | MessageSubmissionStatus::AmbiguousPromptDispatch => Ok(()),
        }
    }

    async fn await_runtime(&self, record: &MessageSubmissionRecord) -> VibexResult<()> {
        let mut attempted_failed_current_recovery = false;
        loop {
            let current = self.required_submission(&record.submission_id)?;
            if current.status != MessageSubmissionStatus::AwaitingRuntime {
                return Ok(());
            }
            let state = match self
                .runtime_selection
                .get_selection_state(&current.session_id)
            {
                Ok(state) => Some(state),
                Err(error)
                    if error.code == "session_runtime_selection_uninitialized"
                        && current.required_runtime_policy
                            != RuntimeSwitchPolicy::ForceFreshSession =>
                {
                    // Imported sessions have no initial runtime yet: seed one
                    // from the desired selection instead of failing the queue.
                    match self
                        .runtime_selection
                        .initialize_session_runtime(
                            &current.session_id,
                            current.desired_runtime_selection.clone(),
                        )
                        .await
                    {
                        Ok(()) => None,
                        Err(error)
                            if error.code == "session_runtime_selection_partially_initialized" =>
                        {
                            None
                        }
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            };
            let state = match state {
                Some(state) => state,
                None => {
                    sleep(self.config.poll_interval).await;
                    continue;
                }
            };
            if state.desired != current.desired_runtime_selection {
                let normalized = self
                    .runtime_selection
                    .resolve_desired_runtime(
                        &current.session_id,
                        &current.desired_runtime_selection,
                    )
                    .await?;
                if normalized != current.desired_runtime_selection {
                    let mut conn = self.open_connection()?;
                    MessageSubmissionRepository::normalize_runtime_selection(
                        &mut conn,
                        &current.submission_id,
                        &current.desired_runtime_selection,
                        &normalized,
                    )?;
                    continue;
                }
            }
            if current.required_runtime_policy == RuntimeSwitchPolicy::ForceFreshSession {
                if let Some(switch_id) = current.required_switch_id.as_ref() {
                    if self.handle_terminal_switch(&current, switch_id)? {
                        return Ok(());
                    }
                } else if state.pending_switch_id.is_some() {
                    // Wait for an existing in-flight switch (such as deferred initial
                    // materialization) to settle before requesting a fresh session.
                    sleep(self.config.poll_interval).await;
                    continue;
                } else {
                    let result = self
                        .runtime_selection
                        .force_fresh_runtime(
                            &current.session_id,
                            format!("message-fresh:{}", current.submission_id.as_str()),
                            current.desired_runtime_selection.clone(),
                        )
                        .await;
                    match result {
                        Ok(response) => {
                            let next = self
                                .runtime_selection
                                .get_selection_state(&current.session_id)?;
                            if next.desired != current.desired_runtime_selection {
                                let mut conn = self.open_connection()?;
                                MessageSubmissionRepository::normalize_runtime_selection(
                                    &mut conn,
                                    &current.submission_id,
                                    &current.desired_runtime_selection,
                                    &next.desired,
                                )?;
                            }
                            let conn = self.open_connection()?;
                            MessageSubmissionRepository::associate_required_switch(
                                &conn,
                                &current.submission_id,
                                &response.switch_id,
                            )?;
                        }
                        Err(error) if is_runtime_revision_conflict(&error) => {}
                        Err(error) => return Err(error),
                    }
                }
                sleep(self.config.poll_interval).await;
                continue;
            }
            if state.effective == current.desired_runtime_selection
                && state.desired == current.desired_runtime_selection
                && state.pending_switch_id.is_none()
                && state.status == SessionRuntimeSelectionStatus::Ready
            {
                let conn = self.open_connection()?;
                MessageSubmissionRepository::advance_status(
                    &conn,
                    &current.submission_id,
                    MessageSubmissionStatus::AwaitingRuntime,
                    MessageSubmissionStatus::ReadyToDispatch,
                )?;
                self.record_queue_wait(&current, RuntimeMetricResult::Success);
                return Ok(());
            }

            if let Some(switch_id) = current.required_switch_id.as_ref() {
                if self.handle_terminal_switch(&current, switch_id)? {
                    return Ok(());
                }
            } else if state.status == SessionRuntimeSelectionStatus::FailedUsingPrevious
                && state.pending_switch_id.is_none()
            {
                let recovering_current = state.effective == current.desired_runtime_selection
                    && state.current_binding_id.is_some();
                let switching_to_new_desired = state.desired != current.desired_runtime_selection;
                if !attempted_failed_current_recovery
                    && (recovering_current || switching_to_new_desired)
                {
                    let result = self
                        .runtime_selection
                        .set_desired_runtime(SetDesiredAgentSessionRuntimeRequest {
                            session_id: current.session_id.clone(),
                            idempotency_key: format!(
                                "message-recover:{}",
                                current.submission_id.as_str()
                            ),
                            expected_revision: state.session_revision,
                            expected_selection_revision: state.selection_revision,
                            desired: current.desired_runtime_selection.clone(),
                            interaction: RuntimeSelectionInteraction::Seamless,
                        })
                        .await;
                    match result {
                        Ok(next) => {
                            attempted_failed_current_recovery = true;
                            if next.desired != current.desired_runtime_selection {
                                let mut conn = self.open_connection()?;
                                MessageSubmissionRepository::normalize_runtime_selection(
                                    &mut conn,
                                    &current.submission_id,
                                    &current.desired_runtime_selection,
                                    &next.desired,
                                )?;
                            }
                            if let Some(switch_id) = next.pending_switch_id.as_ref() {
                                let conn = self.open_connection()?;
                                MessageSubmissionRepository::associate_required_switch(
                                    &conn,
                                    &current.submission_id,
                                    switch_id,
                                )?;
                            }
                            continue;
                        }
                        Err(error) if is_runtime_revision_conflict(&error) => {}
                        Err(error) => return Err(error),
                    }
                } else {
                    let error_code = state
                        .actionable_error
                        .as_ref()
                        .map(|error| error.code.as_str())
                        .unwrap_or("message_submission_runtime_unavailable");
                    // The product sentence alone ("configuration unavailable")
                    // tells the reader nothing about which model or option the
                    // Agent refused, so a recorded refusal travels with it.
                    let error_detail = state
                        .actionable_error
                        .as_ref()
                        .map(|error| match error.detail.as_deref() {
                            Some(detail) => format!("{} {detail}", error.message),
                            None => error.message.clone(),
                        })
                        .unwrap_or_else(|| "required runtime did not become effective".to_string());
                    let conn = self.open_connection()?;
                    MessageSubmissionRepository::fail(
                        &conn,
                        &current.submission_id,
                        MessageSubmissionStatus::AwaitingRuntime,
                        &safe_error_code(error_code),
                        Some(&safe_error_detail(&error_detail)),
                    )?;
                    self.record_queue_wait(&current, RuntimeMetricResult::Failure);
                    return Ok(());
                }
            } else if state.desired == current.desired_runtime_selection {
                if let Some(switch_id) = state.pending_switch_id.as_ref() {
                    let conn = self.open_connection()?;
                    MessageSubmissionRepository::associate_required_switch(
                        &conn,
                        &current.submission_id,
                        switch_id,
                    )?;
                }
            } else {
                let result = self
                    .runtime_selection
                    .set_desired_runtime(SetDesiredAgentSessionRuntimeRequest {
                        session_id: current.session_id.clone(),
                        idempotency_key: format!(
                            "message-runtime:{}",
                            current.submission_id.as_str()
                        ),
                        expected_revision: state.session_revision,
                        expected_selection_revision: state.selection_revision,
                        desired: current.desired_runtime_selection.clone(),
                        interaction: RuntimeSelectionInteraction::Seamless,
                    })
                    .await;
                match result {
                    Ok(next) => {
                        if next.desired != current.desired_runtime_selection {
                            let mut conn = self.open_connection()?;
                            MessageSubmissionRepository::normalize_runtime_selection(
                                &mut conn,
                                &current.submission_id,
                                &current.desired_runtime_selection,
                                &next.desired,
                            )?;
                        }
                        if let Some(switch_id) = next.pending_switch_id.as_ref() {
                            let conn = self.open_connection()?;
                            MessageSubmissionRepository::associate_required_switch(
                                &conn,
                                &current.submission_id,
                                switch_id,
                            )?;
                        }
                    }
                    Err(error) if is_runtime_revision_conflict(&error) => {}
                    Err(error) => return Err(error),
                }
            }
            sleep(self.config.poll_interval).await;
        }
    }

    fn handle_terminal_switch(
        &self,
        record: &MessageSubmissionRecord,
        switch_id: &RuntimeSwitchId,
    ) -> VibexResult<bool> {
        let conn = self.open_connection()?;
        let Some(runtime_switch) = RuntimeSwitchRepository::get(&conn, switch_id)? else {
            return Err(VibexError::storage(
                "message_submission_runtime_switch_missing",
                "required runtime switch was not found",
            ));
        };
        match runtime_switch.status {
            RuntimeSwitchStatus::Cancelled => {
                MessageSubmissionRepository::advance_status(
                    &conn,
                    &record.submission_id,
                    MessageSubmissionStatus::AwaitingRuntime,
                    MessageSubmissionStatus::Cancelled,
                )?;
                self.record_queue_wait(record, RuntimeMetricResult::Cancelled);
                Ok(true)
            }
            RuntimeSwitchStatus::Failed
            | RuntimeSwitchStatus::Superseded
            | RuntimeSwitchStatus::AmbiguousExternalEffect => {
                let error_code = safe_error_code(
                    runtime_switch
                        .error_code
                        .as_deref()
                        .unwrap_or("message_submission_runtime_unavailable"),
                );
                // The journal writes `<code>:<cause>`; the code travels as the
                // failure's own identity, so only the cause is worth keeping.
                let error_detail = RuntimeSelectionActionableError::refusal_detail(
                    &error_code,
                    runtime_switch.error_detail_redacted.as_deref(),
                )
                .unwrap_or_else(|| "required runtime did not become effective".to_string());
                MessageSubmissionRepository::fail(
                    &conn,
                    &record.submission_id,
                    MessageSubmissionStatus::AwaitingRuntime,
                    &error_code,
                    Some(&error_detail),
                )?;
                self.record_queue_wait(
                    record,
                    if runtime_switch.status == RuntimeSwitchStatus::AmbiguousExternalEffect {
                        RuntimeMetricResult::Ambiguous
                    } else {
                        RuntimeMetricResult::Failure
                    },
                );
                Ok(true)
            }
            RuntimeSwitchStatus::Committed => {
                // The caller's selection snapshot predates this switch read. A
                // commit may have made the required runtime effective between
                // those two reads, so classify only from a fresh snapshot.
                let state = self
                    .runtime_selection
                    .get_selection_state(&record.session_id)?;
                if state.effective == record.desired_runtime_selection
                    && state.status == SessionRuntimeSelectionStatus::Ready
                {
                    MessageSubmissionRepository::advance_status(
                        &conn,
                        &record.submission_id,
                        MessageSubmissionStatus::AwaitingRuntime,
                        MessageSubmissionStatus::ReadyToDispatch,
                    )?;
                    self.record_queue_wait(record, RuntimeMetricResult::Success);
                    return Ok(true);
                }
                // A commit settles the selection on what the target binding
                // could apply. An Agent that has no reasoning dimension, or a
                // Model that publishes no mode, drops that control while the
                // switch still commits the runtime that was asked for. An
                // exact comparison then read that settlement as "another
                // runtime took over" and failed the very message the switch it
                // waited for had just made deliverable — the message could
                // never be sent, for a control the Agent never offered.
                //
                // The message stays on the runtime it named only when the
                // committed binding is this switch's own target: a later
                // commit is a different runtime, and that remains a genuine
                // divergence.
                if state.status == SessionRuntimeSelectionStatus::Ready
                    && runtime_switch.target_binding_id.is_some()
                    && state.current_binding_id == runtime_switch.target_binding_id
                    && settled_runtime_target(&record.desired_runtime_selection, &state.effective)
                {
                    let mut conn = self.open_connection()?;
                    MessageSubmissionRepository::normalize_runtime_selection(
                        &mut conn,
                        &record.submission_id,
                        &record.desired_runtime_selection,
                        &state.effective,
                    )?;
                    MessageSubmissionRepository::advance_status(
                        &conn,
                        &record.submission_id,
                        MessageSubmissionStatus::AwaitingRuntime,
                        MessageSubmissionStatus::ReadyToDispatch,
                    )?;
                    self.record_queue_wait(record, RuntimeMetricResult::Success);
                    return Ok(true);
                }
                MessageSubmissionRepository::fail(
                    &conn,
                    &record.submission_id,
                    MessageSubmissionStatus::AwaitingRuntime,
                    "message_submission_runtime_changed_after_commit",
                    Some("required runtime is no longer effective"),
                )?;
                self.record_queue_wait(record, RuntimeMetricResult::Failure);
                Ok(true)
            }
            RuntimeSwitchStatus::Requested
            | RuntimeSwitchStatus::Reserved
            | RuntimeSwitchStatus::WaitingForIdle
            | RuntimeSwitchStatus::Preparing
            | RuntimeSwitchStatus::Prepared
            | RuntimeSwitchStatus::Committing => Ok(false),
        }
    }

    async fn dispatch(&self, record: &MessageSubmissionRecord) -> VibexResult<()> {
        let dispatcher = self.dispatcher.upgrade().ok_or_else(|| {
            VibexError::process(
                "message_submission_dispatcher_unavailable",
                "message submission dispatcher is unavailable",
            )
        })?;
        // Wait for any active non-queued turn (such as `continue_turn` or a
        // direct send) before entering `AboutToPrompt` and without holding the
        // per-session dispatch pause guard, so `vibex_interrupt` and
        // cancellation can still acquire the pause guard immediately and cancel
        // or unblock this queued submission.
        let admission = loop {
            {
                let conn = self.open_connection()?;
                let Some(current) = MessageSubmissionRepository::get(&conn, &record.submission_id)?
                else {
                    return Ok(());
                };
                if current.status != MessageSubmissionStatus::ReadyToDispatch {
                    return Ok(());
                }
            }
            if dispatcher.has_blocking_active_turn(&record.session_id) {
                let notified = self.progress.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                {
                    let conn = self.open_connection()?;
                    if MessageSubmissionRepository::get(&conn, &record.submission_id)?.is_none_or(
                        |current| current.status != MessageSubmissionStatus::ReadyToDispatch,
                    ) {
                        return Ok(());
                    }
                }
                tokio::select! {
                    _ = dispatcher.wait_for_blocking_active_turn(
                        &record.session_id,
                        self.config.fallback_poll_interval,
                    ) => {}
                    _ = &mut notified => {}
                }
                continue;
            }
            let admission = self.pause_session_dispatch(&record.session_id).await?;
            if dispatcher.has_blocking_active_turn(&record.session_id) {
                drop(admission);
                continue;
            }
            // Re-check queue head under the dispatch pause guard: a prioritized
            // submission (e.g. from `interrupt_and_send` / `steer_or_interrupt`)
            // may have jumped ahead of this submission while it was waiting for
            // the active turn to finish. Yield back to the drain loop so the
            // true head dispatches first.
            {
                let conn = self.open_connection()?;
                if MessageSubmissionRepository::get_head_non_terminal(&conn, &record.session_id)?
                    .is_none_or(|head| head.submission_id != record.submission_id)
                {
                    return Ok(());
                }
            }
            break admission;
        };
        let runtime_state = self
            .runtime_selection
            .get_selection_state(&record.session_id)?;
        if runtime_state.status != SessionRuntimeSelectionStatus::Ready
            || runtime_state.desired != record.desired_runtime_selection
            || runtime_state.effective != record.desired_runtime_selection
            || runtime_state.pending_switch_id.is_some()
        {
            let conn = self.open_connection()?;
            MessageSubmissionRepository::advance_status(
                &conn,
                &record.submission_id,
                MessageSubmissionStatus::ReadyToDispatch,
                MessageSubmissionStatus::AwaitingRuntime,
            )?;
            return Ok(());
        }
        let payload = {
            let conn = self.open_connection()?;
            MessageSubmissionRepository::get_payload(&conn, &record.submission_id)?.ok_or_else(
                || {
                    VibexError::storage(
                        "message_submission_payload_missing",
                        "durable message submission payload was not found",
                    )
                },
            )?
        };
        if payload.submission_id != record.submission_id
            || payload.session_id != record.session_id
            || payload.submission_sequence != record.submission_sequence
            || payload.request.session_id != record.session_id
            || payload.request.message_idempotency_key != record.message_idempotency_key
            || payload.request.desired_runtime != record.desired_runtime_selection
        {
            return Err(VibexError::storage(
                "message_submission_payload_mismatch",
                "durable message submission payload does not match its submission",
            ));
        }
        let expected_user_text = payload.request.text.clone();
        let expected_user_attachments = payload.request.attachments.clone();
        let lifecycle = self
            .runtime_lifecycle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let _runtime_lease: Option<RuntimeLeaseGuard> = match lifecycle {
            Some(lifecycle) => Some(
                lifecycle
                    .materialize_internal(
                        record.session_id.clone(),
                        RuntimeLeaseRole::BackgroundWorker,
                        format!("submission:{}", record.submission_id.as_str()),
                    )
                    .await?,
            ),
            None => None,
        };
        if _runtime_lease.is_some() {
            // Materialization may drive an auth-source refresh or unrestorable
            // binding recovery switch that settles optional controls (or yields
            // to a concurrent selection change). Re-check the admission gate
            // before entering `AboutToPrompt` so the submission normalizes or
            // re-awaits instead of failing with `message_submission_runtime_gate_changed`.
            let post_materialize_state = self
                .runtime_selection
                .get_selection_state(&record.session_id)?;
            if post_materialize_state.status != SessionRuntimeSelectionStatus::Ready
                || post_materialize_state.desired != record.desired_runtime_selection
                || post_materialize_state.effective != record.desired_runtime_selection
                || post_materialize_state.pending_switch_id.is_some()
            {
                let mut conn = self.open_connection()?;
                MessageSubmissionRepository::advance_status(
                    &conn,
                    &record.submission_id,
                    MessageSubmissionStatus::ReadyToDispatch,
                    MessageSubmissionStatus::AwaitingRuntime,
                )?;
                if post_materialize_state.status == SessionRuntimeSelectionStatus::Ready
                    && post_materialize_state.pending_switch_id.is_none()
                    && post_materialize_state.desired == post_materialize_state.effective
                    && settled_runtime_target(
                        &record.desired_runtime_selection,
                        &post_materialize_state.effective,
                    )
                {
                    MessageSubmissionRepository::normalize_runtime_selection(
                        &mut conn,
                        &record.submission_id,
                        &record.desired_runtime_selection,
                        &post_materialize_state.effective,
                    )?;
                }
                return Ok(());
            }
        }
        if dispatcher.has_blocking_active_turn(&record.session_id) {
            // A non-queued turn started while materializing the runtime lease.
            // Release the pause guard and stay in `ReadyToDispatch` so the
            // worker loop waits for the active turn to finish cleanly.
            return Ok(());
        }
        let dispatch_start_sequence = {
            let conn = self.open_connection()?;
            TimelineRepository::latest_sequence(&conn, &record.session_id)?
        };
        {
            let conn = self.open_connection()?;
            if MessageSubmissionRepository::get(&conn, &record.submission_id)?
                .is_some_and(|current| current.status == MessageSubmissionStatus::Cancelled)
            {
                return Ok(());
            }
            MessageSubmissionRepository::mark_about_to_prompt(&conn, &record.submission_id)?;
        }
        drop(admission);
        struct DispatchedPromptCleanup<'a> {
            map: &'a Mutex<std::collections::HashMap<MessageSubmissionId, Vec<TimelineItem>>>,
            submission_id: &'a MessageSubmissionId,
        }
        impl Drop for DispatchedPromptCleanup<'_> {
            fn drop(&mut self) {
                self.map
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(self.submission_id);
            }
        }
        let _dispatched_prompt_cleanup = DispatchedPromptCleanup {
            map: &self.dispatched_prompts,
            submission_id: &record.submission_id,
        };
        let result = dispatcher
            .dispatch_message(record.submission_id.clone(), payload.request)
            .await;
        let items = match result {
            Ok(items) => items,
            Err(error) => {
                if is_explicit_pre_dispatch_admission_error(&error) {
                    let conn = self.open_connection()?;
                    let detail =
                        bounded_pre_dispatch_error_detail(&error, PRE_DISPATCH_ERROR_DETAIL);
                    MessageSubmissionRepository::fail(
                        &conn,
                        &record.submission_id,
                        MessageSubmissionStatus::AboutToPrompt,
                        &safe_error_code(&error.code),
                        Some(&detail),
                    )?;
                    return Ok(());
                }
                match self.persisted_dispatch_result(
                    record,
                    dispatch_start_sequence,
                    &expected_user_text,
                    &expected_user_attachments,
                )? {
                    PersistedDispatchResult::Completed(items) => {
                        return self.complete_dispatch(
                            record,
                            &expected_user_text,
                            &expected_user_attachments,
                            &items,
                        );
                    }
                    PersistedDispatchResult::Failed { error_code, items } => {
                        let mut conn = self.open_connection()?;
                        // Durable terminal provider output exists, so the
                        // prompt was delivered before the turn failed: mark
                        // the delivery boundary instead of a pre-dispatch
                        // failure.
                        let user_item = &items[0];
                        MessageSubmissionRepository::fail_after_prompt_dispatch(
                            &mut conn,
                            &record.submission_id,
                            &user_item.id,
                            vibex_core::ExecutionResultRange {
                                start_sequence: user_item.sequence,
                                end_sequence: items
                                    .last()
                                    .map_or(user_item.sequence, |item| item.sequence),
                            },
                            &safe_error_code(&error_code),
                            Some(TERMINAL_PROVIDER_ERROR_DETAIL),
                        )?;
                        return Ok(());
                    }
                    PersistedDispatchResult::NotPersisted => {
                        // AgentManager persists this submission's UserMessage
                        // before it invokes the provider. Without a persisted
                        // UserMessage for this submission, the failure happened
                        // before provider delivery even if another concurrent
                        // turn advanced the session's timeline sequence.
                        let conn = self.open_connection()?;
                        let detail =
                            bounded_pre_dispatch_error_detail(&error, PRE_DISPATCH_ERROR_DETAIL);
                        MessageSubmissionRepository::fail(
                            &conn,
                            &record.submission_id,
                            MessageSubmissionStatus::AboutToPrompt,
                            &safe_error_code(&error.code),
                            Some(&detail),
                        )?;
                        return Ok(());
                    }
                    PersistedDispatchResult::Ambiguous => {
                        let conn = self.open_connection()?;
                        MessageSubmissionRepository::mark_ambiguous(
                            &conn,
                            &record.submission_id,
                            Some(AMBIGUOUS_PROMPT_ERROR_DETAIL),
                        )?;
                        self.record_ambiguous(record);
                        return Ok(());
                    }
                }
            }
        };
        self.complete_dispatch(
            record,
            &expected_user_text,
            &expected_user_attachments,
            &items,
        )
    }

    fn persisted_dispatch_result(
        &self,
        record: &MessageSubmissionRecord,
        dispatch_start_sequence: i64,
        expected_user_text: &str,
        expected_user_attachments: &[vibex_core::MessageAttachment],
    ) -> VibexResult<PersistedDispatchResult> {
        let conn = self.open_connection()?;
        let last_sequence = TimelineRepository::latest_sequence(&conn, &record.session_id)?;
        if last_sequence <= dispatch_start_sequence {
            return Ok(PersistedDispatchResult::NotPersisted);
        }
        let items = TimelineRepository::fetch_range(
            &conn,
            &record.session_id,
            dispatch_start_sequence + 1,
            last_sequence,
        )?;
        let matching_user_index = items.iter().position(|item| {
            matches!(
                &item.payload,
                TimelinePayload::UserMessage(payload)
                    if payload.text == expected_user_text
                        && payload.attachments == expected_user_attachments
            )
        });
        let Some(matching_user_index) = matching_user_index else {
            return Ok(PersistedDispatchResult::NotPersisted);
        };
        let turn_items = &items[matching_user_index + 1..];
        let exhausted_retry = turn_items.iter().any(|item| {
            matches!(
                &item.payload,
                TimelinePayload::Retry(retry)
                    if retry.phase == vibex_core::RetryPhase::Exhausted
            )
        });
        if exhausted_retry {
            let error_code = turn_items
                .iter()
                .rev()
                .find_map(|item| match &item.payload {
                    TimelinePayload::Error(error) => Some(error.code.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| "agent_retry_exhausted".to_string());
            return Ok(PersistedDispatchResult::Failed {
                error_code,
                items: items[matching_user_index..].to_vec(),
            });
        }
        if let Some(item) = turn_items.iter().rev().find(|item| match &item.payload {
            TimelinePayload::Error(_) => true,
            TimelinePayload::AgentMessage(message) => message.is_final,
            _ => false,
        }) {
            match &item.payload {
                TimelinePayload::Error(error) => {
                    return Ok(PersistedDispatchResult::Failed {
                        error_code: error.code.clone(),
                        items: items[matching_user_index..].to_vec(),
                    });
                }
                TimelinePayload::AgentMessage(message) if message.is_final => {
                    return Ok(PersistedDispatchResult::Completed(items));
                }
                _ => unreachable!("terminal timeline item was filtered before matching"),
            }
        }
        let provider_output_persisted = turn_items.iter().any(|item| {
            matches!(
                item.source,
                vibex_core::TimelineSource::Agent | vibex_core::TimelineSource::Provider
            ) && !matches!(
                item.payload,
                TimelinePayload::Error(_)
                    | TimelinePayload::Retry(_)
                    | TimelinePayload::SystemNotice(_)
            )
        });
        Ok(provider_output_persisted
            .then_some(items)
            .map(PersistedDispatchResult::Completed)
            .unwrap_or(PersistedDispatchResult::Ambiguous))
    }

    fn complete_dispatch(
        &self,
        record: &MessageSubmissionRecord,
        expected_user_text: &str,
        expected_user_attachments: &[vibex_core::MessageAttachment],
        items: &[TimelineItem],
    ) -> VibexResult<()> {
        if items
            .iter()
            .any(|item| item.session_id != record.session_id)
        {
            return Err(VibexError::storage(
                "message_submission_result_session_mismatch",
                "message dispatch returned Timeline items for another session",
            ));
        }
        let mut user_items = items
            .iter()
            .filter(|item| matches!(item.payload, TimelinePayload::UserMessage(_)));
        let user_item = user_items.next().ok_or_else(|| {
            VibexError::storage(
                "message_submission_user_timeline_item_missing",
                "message dispatch did not produce a user Timeline item",
            )
        })?;
        if user_items.next().is_some() {
            return Err(VibexError::storage(
                "message_submission_user_timeline_item_ambiguous",
                "message dispatch returned more than one user Timeline item",
            ));
        }
        let TimelinePayload::UserMessage(user_payload) = &user_item.payload else {
            return Err(VibexError::storage(
                "message_submission_user_timeline_item_mismatch",
                "message dispatch user Timeline item has an invalid payload kind",
            ));
        };
        if user_payload.text != expected_user_text
            || user_payload.attachments != expected_user_attachments
        {
            return Err(VibexError::storage(
                "message_submission_user_timeline_item_mismatch",
                "message dispatch user Timeline item does not match the durable payload",
            ));
        }
        let first_sequence = items
            .iter()
            .map(|item| item.sequence)
            .min()
            .ok_or_else(|| {
                VibexError::storage(
                    "message_submission_result_empty",
                    "message dispatch returned no Timeline items",
                )
            })?;
        let last_sequence = items
            .iter()
            .map(|item| item.sequence)
            .max()
            .unwrap_or(first_sequence);
        let provider_correlation_id = items
            .iter()
            .find_map(|item| item.provider_correlation_id.as_deref());
        let mut conn = self.open_connection()?;
        MessageSubmissionRepository::record_dispatch_result(
            &mut conn,
            &record.submission_id,
            &user_item.id,
            provider_correlation_id,
            first_sequence,
            last_sequence,
        )?;
        MessageSubmissionRepository::advance_status(
            &conn,
            &record.submission_id,
            MessageSubmissionStatus::Dispatched,
            MessageSubmissionStatus::Completed,
        )
    }

    fn terminal_outcome(
        &self,
        record: &MessageSubmissionRecord,
    ) -> Option<VibexResult<Vec<TimelineItem>>> {
        match record.status {
            MessageSubmissionStatus::Completed => Some(self.load_result(record)),
            MessageSubmissionStatus::Failed => Some(Err(VibexError::provider(
                record
                    .error_code
                    .clone()
                    .unwrap_or_else(|| "message_submission_failed".to_string()),
                record
                    .error_detail_redacted
                    .clone()
                    .unwrap_or_else(|| "message submission could not be dispatched".to_string()),
            ))),
            MessageSubmissionStatus::Cancelled => Some(Err(VibexError::conflict(
                record
                    .error_code
                    .clone()
                    .unwrap_or_else(|| "message_submission_cancelled".to_string()),
                "message submission was cancelled before dispatch",
            ))),
            MessageSubmissionStatus::AmbiguousPromptDispatch => Some(Err(VibexError::provider(
                record
                    .error_code
                    .clone()
                    .unwrap_or_else(|| "message_submission_prompt_dispatch_ambiguous".to_string()),
                "the provider may have received this message; it was not sent again",
            )
            .with_recovery_hint(
                "Inspect the authoritative timeline before submitting the message again",
            ))),
            MessageSubmissionStatus::AwaitingRuntime
            | MessageSubmissionStatus::ReadyToDispatch
            | MessageSubmissionStatus::AboutToPrompt
            | MessageSubmissionStatus::Dispatched => None,
        }
    }

    async fn wait_for_terminal(
        &self,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<Vec<TimelineItem>> {
        loop {
            let notified = self.progress.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let record = self.required_submission(submission_id)?;
            if let Some(outcome) = self.terminal_outcome(&record) {
                return outcome;
            }
            // The dispatcher drives every transition in this process,
            // so a wake-up normally arrives within a scheduler hop. The
            // timeout covers a record advanced by another process.
            let _ = tokio::time::timeout(self.config.fallback_poll_interval, notified).await;
        }
    }

    async fn wait_for_dispatched_or_terminal(
        &self,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<Vec<TimelineItem>> {
        loop {
            let notified = self.progress.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let record = self.required_submission(submission_id)?;
            if let Some(outcome) = self.terminal_outcome(&record) {
                return outcome;
            }
            if matches!(
                record.status,
                MessageSubmissionStatus::AboutToPrompt | MessageSubmissionStatus::Dispatched
            ) {
                if let Some(items) = self
                    .dispatched_prompts
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(submission_id)
                {
                    return Ok(items.clone());
                }
                if record.status == MessageSubmissionStatus::Dispatched
                    && record.result_first_sequence.is_some()
                    && record.result_last_sequence.is_some()
                {
                    return self.load_result(&record);
                }
            }
            let _ = tokio::time::timeout(self.config.fallback_poll_interval, notified).await;
        }
    }

    fn load_result(&self, record: &MessageSubmissionRecord) -> VibexResult<Vec<TimelineItem>> {
        let (Some(first), Some(last)) = (record.result_first_sequence, record.result_last_sequence)
        else {
            return Err(VibexError::storage(
                "message_submission_result_missing",
                "completed message submission has no durable Timeline result range",
            ));
        };
        let conn = self.open_connection()?;
        TimelineRepository::fetch_range(&conn, &record.session_id, first, last)
    }

    fn terminalize_drive_error(&self, submission_id: &MessageSubmissionId, error: &VibexError) {
        let Ok(record) = self.required_submission(submission_id) else {
            return;
        };
        let Ok(conn) = self.open_connection() else {
            return;
        };
        match record.status {
            MessageSubmissionStatus::AwaitingRuntime | MessageSubmissionStatus::ReadyToDispatch => {
                let fallback = if record.status == MessageSubmissionStatus::AwaitingRuntime {
                    RUNTIME_PREPARATION_ERROR_DETAIL
                } else {
                    PRE_DISPATCH_ERROR_DETAIL
                };
                let detail = bounded_pre_dispatch_error_detail(error, fallback);
                let _ = MessageSubmissionRepository::fail(
                    &conn,
                    submission_id,
                    record.status,
                    &safe_error_code(&error.code),
                    Some(&detail),
                );
                self.record_queue_wait(&record, RuntimeMetricResult::Failure);
            }
            MessageSubmissionStatus::AboutToPrompt => {
                if MessageSubmissionRepository::mark_ambiguous(
                    &conn,
                    submission_id,
                    Some(AMBIGUOUS_PROMPT_ERROR_DETAIL),
                )
                .is_ok()
                {
                    self.record_ambiguous(&record);
                }
            }
            MessageSubmissionStatus::Dispatched => {
                let _ = MessageSubmissionRepository::advance_status(
                    &conn,
                    submission_id,
                    MessageSubmissionStatus::Dispatched,
                    MessageSubmissionStatus::Completed,
                );
            }
            MessageSubmissionStatus::Completed
            | MessageSubmissionStatus::Failed
            | MessageSubmissionStatus::Cancelled
            | MessageSubmissionStatus::AmbiguousPromptDispatch => {}
        }
    }

    fn finish_session_worker(&self, session_id: &VibexSessionId) {
        self.watched_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id);
    }

    fn record_queue_wait(&self, record: &MessageSubmissionRecord, result: RuntimeMetricResult) {
        let duration_ms = unix_timestamp_ms()
            .saturating_sub(record.created_at_ms)
            .max(0) as u64;
        self.observability.observe_duration_ms(
            RuntimeMetricName::QueuedMessageWait,
            None,
            result,
            duration_ms,
        );
        RuntimeLogContext::new("queued_message_wait")
            .with_logical_session_id(&record.session_id)
            .emit(
                if result == RuntimeMetricResult::Success {
                    RuntimeLogLevel::Debug
                } else {
                    RuntimeLogLevel::Warn
                },
                "runtime_queued_message_wait",
                result,
                record.error_code.as_deref(),
                Some(duration_ms),
            );
    }

    fn record_ambiguous(&self, record: &MessageSubmissionRecord) {
        self.observability.increment(
            RuntimeMetricName::AmbiguousPromptDispatch,
            None,
            RuntimeMetricResult::Ambiguous,
        );
        RuntimeLogContext::new("prompt_dispatch")
            .with_logical_session_id(&record.session_id)
            .emit(
                RuntimeLogLevel::Warn,
                "runtime_prompt_dispatch_ambiguous",
                RuntimeMetricResult::Ambiguous,
                Some("message_submission_prompt_dispatch_ambiguous"),
                None,
            );
    }

    fn has_non_terminal(&self, session_id: &VibexSessionId) -> VibexResult<bool> {
        Ok(self.head_non_terminal(session_id)?.is_some())
    }

    fn head_non_terminal(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<MessageSubmissionRecord>> {
        let conn = self.open_connection()?;
        MessageSubmissionRepository::get_head_non_terminal(&conn, session_id)
    }

    fn required_submission(
        &self,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<MessageSubmissionRecord> {
        let conn = self.open_connection()?;
        MessageSubmissionRepository::get(&conn, submission_id)?.ok_or_else(|| {
            VibexError::storage(
                "message_submission_missing",
                "durable message submission was not found",
            )
        })
    }

    fn open_connection(&self) -> VibexResult<PooledDbConnection> {
        self.db_pool.open()
    }

    /// Wakes every waiter parked in [`Self::wait_for_terminal`].
    pub fn notify_progress(&self) {
        self.publish_progress();
    }

    /// Wakes every waiter parked in [`Self::wait_for_terminal`].
    fn publish_progress(&self) {
        // `notify_waiters` reaches tasks already parked; `notify_one` leaves a
        // permit for one that read the record just before the transition and
        // has not parked yet.
        self.progress.notify_waiters();
        self.progress.notify_one();
    }
}

fn is_runtime_revision_conflict(error: &VibexError) -> bool {
    matches!(
        error.code.as_str(),
        "runtime_switch_revision_conflict" | "desired_selection_revision_conflict"
    )
}

/// Whether a committed switch delivered the runtime a queued message asked for.
///
/// The commit writes the selection the target binding converged on, so an
/// optional control the Agent could not apply is absent from the effective
/// selection while the route itself — Agent, auth source and Model — is exactly
/// the one requested. Treating that as a different runtime failed the message
/// on a control the Agent never offered, which is the state a reader then could
/// not clear.
///
/// What still counts as a different runtime: another Agent, another auth
/// source, another Model. The commit never substitutes those, so a divergence
/// there means a later selection took the session instead of the switch this
/// message waited for.
fn settled_runtime_target(
    requested: &SessionRuntimeSelection,
    effective: &SessionRuntimeSelection,
) -> bool {
    requested.agent_id == effective.agent_id
        && requested.auth_source == effective.auth_source
        && requested.model == effective.model
}

fn safe_error_code(code: &str) -> String {
    let code = code
        .chars()
        .filter(|character| !character.is_control())
        .take(160)
        .collect::<String>();
    if code.is_empty() {
        "message_submission_failed".to_string()
    } else {
        code
    }
}

fn safe_error_detail(message: &str) -> String {
    message
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(512)
        .collect()
}

fn is_explicit_pre_dispatch_admission_error(error: &VibexError) -> bool {
    matches!(
        error.code.as_str(),
        "agent_turn_already_running"
            | "agent_turn_interrupted"
            | "empty_agent_message"
            | "session_not_found"
            | "session_archived"
            | "invalid_state_transition"
            | "message_submission_runtime_state_missing"
            | "message_submission_runtime_selection_missing"
            | "message_submission_runtime_gate_changed"
            | "message_submission_reasoning_effort_mismatch"
            | "message_submission_runtime_binding_missing"
    )
}

fn bounded_pre_dispatch_error_detail(error: &VibexError, fallback: &str) -> String {
    let refusal = error
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.key == "agentRefusal")
        .map(|diagnostic| diagnostic.value.trim())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            error
                .diagnostics
                .iter()
                .find(|diagnostic| diagnostic.key == "rpcMessage")
                .map(|diagnostic| diagnostic.value.trim())
                .filter(|value| !value.is_empty())
        });
    let Some(refusal) = refusal else {
        return fallback.to_string();
    };
    let config_key = error
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.key == "configKey")
        .map(|diagnostic| diagnostic.value.trim())
        .filter(|value| !value.is_empty());
    let combined = match config_key {
        Some(key) => format!("{key}: {refusal}"),
        None => refusal.to_string(),
    };
    let sanitized = safe_error_detail(combined.trim());
    if sanitized.trim().is_empty() {
        fallback.to_string()
    } else {
        sanitized
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use tokio::sync::Notify;
    use vibex_core::{
        AcpAdapterId, AgentId, AgentMessagePayload, AgentSession, AgentSessionSafety,
        AgentSessionState, MAX_MESSAGE_IDEMPOTENCY_KEY_LEN, ProviderProfileId, RequestId,
        RuntimeBindingId, RuntimeSelectionActionableError, SessionRuntimeSelection,
        TimelineErrorPayload, TimelineRedactionState, TimelineSource, UserMessageDelivery,
        UserMessagePayload, WorkspaceMode, unix_timestamp_ms,
    };
    use vibex_db::{RuntimeSwitchReserveRequest, SessionRepository, WorkspaceRepository};

    use super::*;

    struct MockRuntimeSelection {
        db_path: PathBuf,
        states: Mutex<HashMap<VibexSessionId, AgentSessionRuntimeSelectionState>>,
        scripted_reads: Mutex<HashMap<VibexSessionId, VecDeque<AgentSessionRuntimeSelectionState>>>,
        set_calls: AtomicUsize,
        fresh_calls: AtomicUsize,
        normalized_desired: Mutex<Option<SessionRuntimeSelection>>,
        set_desired_error: Mutex<Option<VibexError>>,
        keep_failed_on_set: AtomicBool,
    }

    #[async_trait]
    impl MessageRuntimeSelection for MockRuntimeSelection {
        fn get_selection_state(
            &self,
            session_id: &VibexSessionId,
        ) -> VibexResult<AgentSessionRuntimeSelectionState> {
            if let Some(state) = self
                .scripted_reads
                .lock()
                .unwrap()
                .get_mut(session_id)
                .and_then(VecDeque::pop_front)
            {
                return Ok(state);
            }
            self.states
                .lock()
                .unwrap()
                .get(session_id)
                .cloned()
                .ok_or_else(|| {
                    VibexError::validation("session_not_found", "Agent session was not found")
                })
        }

        async fn resolve_desired_runtime(
            &self,
            _session_id: &VibexSessionId,
            desired: &SessionRuntimeSelection,
        ) -> VibexResult<SessionRuntimeSelection> {
            Ok(self
                .normalized_desired
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| desired.clone()))
        }

        async fn set_desired_runtime(
            &self,
            request: SetDesiredAgentSessionRuntimeRequest,
        ) -> VibexResult<AgentSessionRuntimeSelectionState> {
            self.set_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(error) = self.set_desired_error.lock().unwrap().clone() {
                return Err(error);
            }
            let mut states = self.states.lock().unwrap();
            let state = states.get_mut(&request.session_id).ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
            if self.keep_failed_on_set.load(Ordering::SeqCst) {
                return Ok(state.clone());
            }
            let resolved = self
                .normalized_desired
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(request.desired);
            state.desired = resolved.clone();
            state.effective = resolved;
            state.status = SessionRuntimeSelectionStatus::Ready;
            state.actionable_error = None;
            state.selection_revision += 1;
            state.pending_switch_id = None;
            Ok(state.clone())
        }

        async fn force_fresh_runtime(
            &self,
            session_id: &VibexSessionId,
            idempotency_key: String,
            target: SessionRuntimeSelection,
        ) -> VibexResult<SwitchAgentSessionRuntimeResponse> {
            self.fresh_calls.fetch_add(1, Ordering::SeqCst);
            let mut states = self.states.lock().unwrap();
            let state = states.get_mut(session_id).ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
            let mut conn = open_database(&self.db_path)?;
            let runtime_switch = RuntimeSwitchRepository::reserve(
                &mut conn,
                RuntimeSwitchId::new(),
                &RuntimeSwitchReserveRequest {
                    session_id: session_id.clone(),
                    idempotency_key,
                    expected_revision: state.session_revision,
                    expected_current_binding_id: state.current_binding_id.clone(),
                    desired_selection_revision: state.selection_revision + 1,
                    target_binding_id: None,
                    target_agent_id: target.agent_id.clone(),
                    target_adapter_id: AcpAdapterId::parse("test-acp-adapter")?,
                    target_auth_source: target.auth_source.clone(),
                    target_auth_source_revision: 1,
                    requested_policy: Some(
                        serde_json::to_value(RuntimeSwitchPolicy::ForceFreshSession)
                            .expect("fresh runtime policy should serialize"),
                    ),
                    active_work_policy: None,
                    requested_session_config: None,
                },
            )?;
            for (from, to) in [
                (
                    RuntimeSwitchStatus::Reserved,
                    RuntimeSwitchStatus::Preparing,
                ),
                (
                    RuntimeSwitchStatus::Preparing,
                    RuntimeSwitchStatus::Prepared,
                ),
                (
                    RuntimeSwitchStatus::Prepared,
                    RuntimeSwitchStatus::Committing,
                ),
                (
                    RuntimeSwitchStatus::Committing,
                    RuntimeSwitchStatus::Committed,
                ),
            ] {
                RuntimeSwitchRepository::advance_status(
                    &conn,
                    &runtime_switch.switch_id,
                    from,
                    to,
                )?;
            }
            state.desired = target.clone();
            state.effective = target;
            state.status = SessionRuntimeSelectionStatus::Ready;
            state.session_revision += 1;
            state.selection_revision += 1;
            state.activation_generation += 1;
            state.pending_switch_id = None;
            Ok(SwitchAgentSessionRuntimeResponse {
                switch_id: runtime_switch.switch_id,
                status: RuntimeSwitchStatus::Committed,
                session_revision: state.session_revision,
                current_binding_id: state.current_binding_id.clone(),
                target_binding_id: runtime_switch.target_binding_id,
            })
        }

        async fn initialize_session_runtime(
            &self,
            session_id: &VibexSessionId,
            desired: SessionRuntimeSelection,
        ) -> VibexResult<()> {
            let mut states = self.states.lock().unwrap();
            let state = states.get_mut(session_id).ok_or_else(|| {
                VibexError::validation("session_not_found", "Agent session was not found")
            })?;
            state.desired = desired.clone();
            state.effective = desired;
            state.status = SessionRuntimeSelectionStatus::Preparing;
            state.selection_revision += 1;
            Ok(())
        }
    }

    struct MockDispatcher {
        db_path: PathBuf,
        calls: AtomicUsize,
        block: AtomicBool,
        started: Notify,
        release: Notify,
        dispatched: Mutex<Vec<(VibexSessionId, String, String)>>,
        failure_message: Mutex<Option<String>>,
        fail_after_output: AtomicBool,
        fail_after_exhausted_retry: AtomicBool,
    }

    #[async_trait]
    impl MessageDispatchExecutor for MockDispatcher {
        async fn dispatch_message(
            &self,
            _submission_id: MessageSubmissionId,
            request: SendAgentMessageRequest,
        ) -> VibexResult<Vec<TimelineItem>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.dispatched.lock().unwrap().push((
                request.session_id.clone(),
                request.message_idempotency_key.clone(),
                request
                    .desired_runtime
                    .model_id()
                    .unwrap_or_default()
                    .to_string(),
            ));
            self.started.notify_one();
            if self.block.swap(false, Ordering::SeqCst) {
                self.release.notified().await;
            }
            let failure_message = self.failure_message.lock().unwrap().take();
            if let Some(message) = failure_message.as_ref()
                && !self.fail_after_output.load(Ordering::SeqCst)
                && !self.fail_after_exhausted_retry.load(Ordering::SeqCst)
            {
                return Err(VibexError::provider("mock_dispatch_failed", message));
            }
            let mut conn = open_database(&self.db_path)?;
            let user = TimelineRepository::append(
                &mut conn,
                &request.session_id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: request.text,
                    attachments: request.attachments,
                    ..Default::default()
                }),
                request.correlation_id.as_ref(),
                None,
                TimelineRedactionState::None,
            )?;
            if failure_message.is_some() && self.fail_after_output.load(Ordering::SeqCst) {
                TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Provider,
                    TimelinePayload::Error(TimelineErrorPayload {
                        code: "mock_transient_provider_error".to_string(),
                        message: "the provider recovered before its final response".to_string(),
                        recoverable: true,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
            }
            if self.fail_after_exhausted_retry.load(Ordering::SeqCst)
                && let Some(message) = failure_message.as_ref()
            {
                TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Provider,
                    TimelinePayload::Retry(vibex_core::AgentRetryPayload {
                        kind: vibex_core::RetryKind::ModelRequest,
                        phase: vibex_core::RetryPhase::Exhausted,
                        attempt: Some(3),
                        max_attempts: Some(3),
                        delay_ms: None,
                        reason: Some("retry budget exhausted".to_string()),
                    }),
                    request.correlation_id.as_ref(),
                    Some("mock-retry"),
                    TimelineRedactionState::None,
                )?;
                TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Provider,
                    TimelinePayload::Error(TimelineErrorPayload {
                        code: "provider_retry_exhausted".to_string(),
                        message: "retry budget exhausted".to_string(),
                        recoverable: true,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                return Err(VibexError::provider("mock_dispatch_failed", message));
            }
            let agent = TimelineRepository::append(
                &mut conn,
                &request.session_id,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "completed".to_string(),
                    is_final: true,
                }),
                request.correlation_id.as_ref(),
                Some("mock-dispatch"),
                TimelineRedactionState::None,
            )?;
            if let Some(message) = failure_message {
                return Err(VibexError::provider("mock_dispatch_failed", message));
            }
            Ok(vec![user, agent])
        }
    }

    fn temp_db_path(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-message-submission-{label}-{}.db",
            RequestId::new().as_str()
        ))
    }

    fn cleanup_db(path: PathBuf) {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("db-wal"));
        let _ = fs::remove_file(path.with_extension("db-shm"));
    }

    fn selection(model: &str) -> SessionRuntimeSelection {
        SessionRuntimeSelection::provider(
            AgentId::parse("codex").unwrap(),
            ProviderProfileId::parse("provider_codex_local").unwrap(),
            model,
        )
    }

    fn pi_selection(
        model: &str,
        reasoning_effort: Option<&str>,
        mode_id: Option<&str>,
    ) -> SessionRuntimeSelection {
        SessionRuntimeSelection {
            reasoning_effort: reasoning_effort.map(str::to_string),
            mode_id: mode_id.map(str::to_string),
            ..SessionRuntimeSelection::provider(
                AgentId::parse("pi").unwrap(),
                ProviderProfileId::parse("provider_pi_test").unwrap(),
                model,
            )
        }
    }

    fn seed_session(
        db_path: &Path,
        label: &str,
        effective: SessionRuntimeSelection,
    ) -> VibexSessionId {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        let workspace_root = std::env::temp_dir().join(format!(
            "vibex-message-workspace-{label}-{}",
            RequestId::new().as_str()
        ));
        fs::create_dir_all(&workspace_root).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &workspace_root, WorkspaceMode::CurrentCheckout)
                .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: label.to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: effective.agent_id,
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        session.id
    }

    fn harness(
        db_path: &Path,
        session_id: &VibexSessionId,
        initial: SessionRuntimeSelection,
        block_dispatch: bool,
    ) -> (
        Arc<MessageSubmissionCoordinator>,
        Arc<MockRuntimeSelection>,
        Arc<MockDispatcher>,
    ) {
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.to_path_buf(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial,
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let dispatcher = Arc::new(MockDispatcher {
            db_path: db_path.to_path_buf(),
            calls: AtomicUsize::new(0),
            block: AtomicBool::new(block_dispatch),
            started: Notify::new(),
            release: Notify::new(),
            dispatched: Mutex::new(Vec::new()),
            failure_message: Mutex::new(None),
            fail_after_output: AtomicBool::new(false),
            fail_after_exhausted_retry: AtomicBool::new(false),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                db_path,
                runtime.clone(),
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig {
                    poll_interval: Duration::from_millis(2),
                    fallback_poll_interval: Duration::from_millis(2),
                },
            )
            .unwrap(),
        );
        (coordinator, runtime, dispatcher)
    }

    fn request(
        session_id: &VibexSessionId,
        key: &str,
        desired_runtime: SessionRuntimeSelection,
    ) -> SendAgentMessageRequest {
        let reasoning_effort = desired_runtime.reasoning_effort.clone();
        SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: session_id.clone(),
            message_idempotency_key: key.to_string(),
            desired_runtime,
            text: "durable message".to_string(),
            attachments: Vec::new(),
            reasoning_effort,
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: vibex_core::MessageProvenance::HumanInput,
        }
    }

    fn seed_timeline_turns(db_path: &Path, session_id: &VibexSessionId) {
        let mut conn = open_database(db_path).unwrap();
        for (source, payload) in [
            (
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "first".to_string(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            (
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "first answer".to_string(),
                    is_final: true,
                }),
            ),
            (
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "original".to_string(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            (
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "original answer".to_string(),
                    is_final: true,
                }),
            ),
        ] {
            TimelineRepository::append(
                &mut conn,
                session_id,
                source,
                payload,
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
        }
    }

    #[tokio::test]
    async fn replacing_user_message_reuses_session_and_truncates_tail() {
        let db_path = temp_db_path("replace-in-place");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "replace-in-place", initial.clone());
        seed_timeline_turns(&db_path, &session_id);
        let original_request = request(&session_id, "original-submission", initial.clone());
        {
            let mut conn = open_database(&db_path).unwrap();
            let original = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &original_request,
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &original.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            MessageSubmissionRepository::mark_about_to_prompt(&conn, &original.submission_id)
                .unwrap();
            let page = TimelineRepository::fetch_after(&conn, &session_id, None, 20).unwrap();
            MessageSubmissionRepository::record_dispatch_result(
                &mut conn,
                &original.submission_id,
                &page.items[2].id,
                Some("original-provider"),
                3,
                4,
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &original.submission_id,
                MessageSubmissionStatus::Dispatched,
                MessageSubmissionStatus::Completed,
            )
            .unwrap();
        }
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let replace_request = ReplaceUserMessageRequest {
            user_sequence: 3,
            expected_end_sequence: 4,
            message: request(&session_id, "edit-in-place", initial),
        };
        let mut replace_request = replace_request;
        replace_request.message.text = "edited".to_string();

        let result = coordinator
            .replace_user_message(replace_request.clone())
            .await
            .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(runtime.fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            dispatcher.dispatched.lock().unwrap()[0].0,
            session_id,
            "edited message must dispatch in the original logical session"
        );

        let conn = open_database(&db_path).unwrap();
        let page = TimelineRepository::fetch_after(&conn, &session_id, None, 20).unwrap();
        assert_eq!(page.items.len(), 4);
        assert_eq!(page.items[0].sequence, 1);
        assert_eq!(page.items[1].sequence, 2);
        assert_eq!(page.items[2].sequence, 3);
        assert_eq!(page.items[3].sequence, 4);
        assert!(matches!(
            &page.items[2].payload,
            TimelinePayload::UserMessage(message) if message.text == "edited"
        ));
        assert!(matches!(
            &page.items[3].payload,
            TimelinePayload::AgentMessage(message) if message.text == "completed"
        ));
        assert_eq!(SessionRepository::list(&conn, false).unwrap().len(), 1);

        let superseded =
            MessageSubmissionRepository::get_by_key(&conn, &session_id, "original-submission")
                .unwrap()
                .unwrap();
        assert_eq!(superseded.status, MessageSubmissionStatus::Cancelled);
        assert_eq!(
            superseded.error_code.as_deref(),
            Some("message_submission_superseded_by_edit")
        );
        drop(conn);

        coordinator
            .replace_user_message(replace_request)
            .await
            .unwrap();
        assert_eq!(runtime.fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        let old_retry_error = coordinator.submit(original_request).await.unwrap_err();
        assert_eq!(
            old_retry_error.code,
            "message_submission_superseded_by_edit"
        );
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn startup_resumes_edited_message_with_fresh_runtime() {
        let db_path = temp_db_path("replace-startup");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "replace-startup", initial.clone());
        seed_timeline_turns(&db_path, &session_id);
        let mut message = request(&session_id, "edit-startup", initial.clone());
        message.text = "edited after restart".to_string();
        let record = {
            let mut conn = open_database(&db_path).unwrap();
            MessageSubmissionRepository::replace_latest_user_message(
                &mut conn,
                MessageSubmissionId::new(),
                &message,
                3,
                4,
            )
            .unwrap()
        };
        let (coordinator, runtime, dispatcher) = harness(&db_path, &session_id, initial, false);

        let report = coordinator.reconcile_on_startup().unwrap();
        assert_eq!(report.resumed_sessions, 1);
        let items = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.wait_for_terminal(&record.submission_id),
        )
        .await
        .expect("startup reconciliation should finish edited submission")
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(runtime.fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.dispatched.lock().unwrap()[0].0, session_id);
        cleanup_db(db_path);
    }

    #[test]
    fn replacing_user_message_rejects_stale_timeline_without_mutation() {
        let db_path = temp_db_path("replace-stale");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "replace-stale", initial.clone());
        seed_timeline_turns(&db_path, &session_id);
        let mut conn = open_database(&db_path).unwrap();
        let mut message = request(&session_id, "edit-stale", initial);
        message.text = "edited".to_string();
        let error = MessageSubmissionRepository::replace_latest_user_message(
            &mut conn,
            MessageSubmissionId::new(),
            &message,
            3,
            99,
        )
        .unwrap_err();
        assert_eq!(error.code, "message_edit_source_changed");
        let page = TimelineRepository::fetch_after(&conn, &session_id, None, 20).unwrap();
        assert_eq!(page.items.len(), 4);
        assert!(
            MessageSubmissionRepository::get_by_key(&conn, &session_id, "edit-stale")
                .unwrap()
                .is_none()
        );
        cleanup_db(db_path);
    }

    fn enqueue_with_committed_switch(
        db_path: &Path,
        session_id: &VibexSessionId,
        key: &str,
        desired: &SessionRuntimeSelection,
    ) -> (MessageSubmissionRecord, RuntimeSwitchId) {
        let mut conn = open_database(db_path).unwrap();
        let submission = MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &request(session_id, key, desired.clone()),
        )
        .unwrap();
        let runtime_switch = RuntimeSwitchRepository::reserve(
            &mut conn,
            RuntimeSwitchId::new(),
            &RuntimeSwitchReserveRequest {
                session_id: session_id.clone(),
                idempotency_key: format!("{key}-switch"),
                expected_revision: 0,
                expected_current_binding_id: None,
                desired_selection_revision: 1,
                target_binding_id: None,
                target_agent_id: desired.agent_id.clone(),
                target_adapter_id: AcpAdapterId::parse("test-acp-adapter").unwrap(),
                target_auth_source: desired.auth_source.clone(),
                target_auth_source_revision: 1,
                requested_policy: None,
                active_work_policy: None,
                requested_session_config: None,
            },
        )
        .unwrap();
        for (from, to) in [
            (
                RuntimeSwitchStatus::Reserved,
                RuntimeSwitchStatus::Preparing,
            ),
            (
                RuntimeSwitchStatus::Preparing,
                RuntimeSwitchStatus::Prepared,
            ),
            (
                RuntimeSwitchStatus::Prepared,
                RuntimeSwitchStatus::Committing,
            ),
            (
                RuntimeSwitchStatus::Committing,
                RuntimeSwitchStatus::Committed,
            ),
        ] {
            RuntimeSwitchRepository::advance_status(&conn, &runtime_switch.switch_id, from, to)
                .unwrap();
        }
        MessageSubmissionRepository::associate_required_switch(
            &conn,
            &submission.submission_id,
            &runtime_switch.switch_id,
        )
        .unwrap();
        (submission, runtime_switch.switch_id)
    }

    /// The same fixture, with the switch pointing at a real target binding.
    ///
    /// A commit that settled the runtime is only distinguishable from another
    /// selection taking the session over by the binding it committed, so the
    /// convergent case needs the switch's own target row to compare against.
    fn enqueue_with_committed_switch_and_target(
        db_path: &Path,
        session_id: &VibexSessionId,
        key: &str,
        desired: &SessionRuntimeSelection,
    ) -> (MessageSubmissionRecord, RuntimeSwitchId, RuntimeBindingId) {
        let (submission, switch_id) =
            enqueue_with_committed_switch(db_path, session_id, key, desired);
        let binding_id = RuntimeBindingId::new();
        {
            let conn = open_database(db_path).unwrap();
            conn.execute(
                "UPDATE runtime_switches SET target_binding_id = ?2 WHERE switch_id = ?1",
                rusqlite::params![switch_id.as_str(), binding_id.as_str()],
            )
            .unwrap();
        }
        (submission, switch_id, binding_id)
    }

    #[tokio::test]
    async fn prepared_submission_does_not_dispatch_until_wait_starts() {
        let db_path = temp_db_path("prepared-cancellation-fence");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "prepared cancellation fence", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);

        let submission_id = coordinator
            .prepare_submission(request(&session_id, "prepared", initial))
            .unwrap();

        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        let state = coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id,
                message_idempotency_key: "prepared".to_string(),
            })
            .unwrap();
        assert_eq!(state.submission_id, submission_id);
        assert_eq!(state.status, MessageSubmissionStatus::AwaitingRuntime);

        let items = coordinator
            .wait_for_submission(&submission_id)
            .await
            .unwrap();
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(items.len(), 2);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn normalized_runtime_selection_updates_submission_before_dispatch() {
        let db_path = temp_db_path("normalized-runtime");
        let initial = pi_selection("old-model", Some("off"), Some("off"));
        let normalized = pi_selection("gpt-5.6-sol", Some("off"), Some("off"));
        let requested = pi_selection("gpt-5.6-sol", Some("high"), Some("high"));
        let session_id = seed_session(&db_path, "normalized-runtime", initial.clone());
        let (coordinator, runtime, dispatcher) = harness(&db_path, &session_id, initial, false);
        *runtime.normalized_desired.lock().unwrap() = Some(normalized.clone());

        let items = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.submit(request(&session_id, "normalized-runtime", requested)),
        )
        .await
        .expect("normalized runtime submission should not wait forever")
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);

        let conn = open_database(&db_path).unwrap();
        let record =
            MessageSubmissionRepository::get_by_key(&conn, &session_id, "normalized-runtime")
                .unwrap()
                .unwrap();
        assert_eq!(record.desired_runtime_selection, normalized);
        let payload = MessageSubmissionRepository::get_payload(&conn, &record.submission_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            payload.request.desired_runtime,
            record.desired_runtime_selection
        );
        assert_eq!(payload.request.reasoning_effort.as_deref(), Some("off"));
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn concurrent_same_key_dispatches_once_and_reuses_timeline_range() {
        let db_path = temp_db_path("idempotent");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "idempotent", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let first = {
            let coordinator = coordinator.clone();
            let request = request(&session_id, "same-key", initial.clone());
            tokio::spawn(async move { coordinator.submit(request).await })
        };
        let second = {
            let coordinator = coordinator.clone();
            let request = request(&session_id, "same-key", initial);
            tokio::spawn(async move { coordinator.submit(request).await })
        };

        let first_items = first.await.unwrap().unwrap();
        let second_items = second.await.unwrap().unwrap();
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 0);
        assert_eq!(first_items, second_items);
        assert_eq!(first_items.len(), 2);
        cleanup_db(db_path);
    }

    /// A queue entry that outlived its own send is replayed with the key that
    /// send used. The replay must join the existing submission instead of
    /// dispatching the message a second time — this is what makes a restart
    /// between handing a message over and persisting its removal harmless.
    #[tokio::test]
    async fn a_replay_under_the_original_key_does_not_dispatch_again() {
        let db_path = temp_db_path("queued-replay");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "queued-replay", initial.clone());
        let key = format!("gpui:queued:{}", RequestId::new().as_str());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);

        let sent = coordinator
            .submit(request(&session_id, &key, initial.clone()))
            .await
            .unwrap();
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);

        // The restart restored the entry before its removal reached the file.
        let replayed = coordinator
            .submit(request(&session_id, &key, initial))
            .await
            .unwrap();
        assert_eq!(
            dispatcher.calls.load(Ordering::SeqCst),
            1,
            "the replayed entry must join the original submission"
        );
        assert_eq!(replayed, sent);
        let conn = open_database(&db_path).unwrap();
        let record = MessageSubmissionRepository::get_by_key(&conn, &session_id, &key)
            .unwrap()
            .unwrap();
        assert_eq!(record.status, MessageSubmissionStatus::Completed);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn caller_drop_does_not_cancel_detached_dispatch() {
        let db_path = temp_db_path("caller-drop");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "caller-drop", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), true);
        let handle = {
            let coordinator = coordinator.clone();
            let request = request(&session_id, "drop-key", initial);
            tokio::spawn(async move { coordinator.submit(request).await })
        };
        dispatcher.started.notified().await;
        handle.abort();
        dispatcher.release.notify_waiters();

        let record = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let conn = open_database(&db_path).unwrap();
                let record =
                    MessageSubmissionRepository::get_by_key(&conn, &session_id, "drop-key")
                        .unwrap()
                        .unwrap();
                if record.status == MessageSubmissionStatus::Completed {
                    break record;
                }
                sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(record.status, MessageSubmissionStatus::Completed);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn same_session_submissions_dispatch_in_durable_sequence_order() {
        let db_path = temp_db_path("ordered");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "ordered", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), true);
        let first_started = dispatcher.started.notified();
        let first = {
            let coordinator = coordinator.clone();
            let request = request(&session_id, "ordered-1", selection("gpt-5.1"));
            tokio::spawn(async move { coordinator.submit(request).await })
        };
        first_started.await;
        let second = {
            let coordinator = coordinator.clone();
            let request = request(&session_id, "ordered-2", selection("gpt-5.2"));
            tokio::spawn(async move { coordinator.submit(request).await })
        };

        sleep(Duration::from_millis(30)).await;
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        dispatcher.release.notify_one();
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();

        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 2);
        let dispatched = dispatcher.dispatched.lock().unwrap();
        assert_eq!(
            dispatched
                .iter()
                .map(|(_, key, model)| (key.as_str(), model.as_str()))
                .collect::<Vec<_>>(),
            vec![("ordered-1", "gpt-5.1"), ("ordered-2", "gpt-5.2")]
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn different_sessions_dispatch_in_parallel() {
        let db_path = temp_db_path("parallel");
        let initial = selection("gpt-5");
        let first_session = seed_session(&db_path, "parallel-1", initial.clone());
        let second_session = seed_session(&db_path, "parallel-2", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &first_session, initial.clone(), true);
        runtime.states.lock().unwrap().insert(
            second_session.clone(),
            AgentSessionRuntimeSelectionState {
                desired: initial.clone(),
                effective: initial.clone(),
                status: SessionRuntimeSelectionStatus::Ready,
                session_revision: 0,
                selection_revision: 0,
                current_binding_id: None,
                activation_generation: 0,
                pending_switch_id: None,
                actionable_error: None,
            },
        );
        let first_started = dispatcher.started.notified();
        let first = {
            let coordinator = coordinator.clone();
            let request = request(&first_session, "parallel-1", initial.clone());
            tokio::spawn(async move { coordinator.submit(request).await })
        };
        first_started.await;

        let second_items = tokio::time::timeout(
            Duration::from_secs(1),
            coordinator.submit(request(&second_session, "parallel-2", initial)),
        )
        .await
        .expect("second session should not wait for the first session")
        .unwrap();
        assert_eq!(second_items.len(), 2);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);

        dispatcher.release.notify_one();
        first.await.unwrap().unwrap();
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn dispatch_rechecks_runtime_gate_before_prompt_boundary() {
        let db_path = temp_db_path("dispatch-runtime-recheck");
        let desired = selection("gpt-5");
        let changed = selection("gpt-5.2");
        let session_id = seed_session(&db_path, "dispatch-runtime-recheck", desired.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, desired.clone(), false);
        let ready = {
            let mut conn = open_database(&db_path).unwrap();
            let record = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &request(&session_id, "dispatch-runtime-recheck", desired),
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &record.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            coordinator
                .required_submission(&record.submission_id)
                .unwrap()
        };
        runtime.states.lock().unwrap().insert(
            session_id,
            AgentSessionRuntimeSelectionState {
                desired: changed.clone(),
                effective: changed,
                status: SessionRuntimeSelectionStatus::Ready,
                session_revision: 1,
                selection_revision: 1,
                current_binding_id: None,
                activation_generation: 1,
                pending_switch_id: None,
                actionable_error: None,
            },
        );

        coordinator.drive_submission(&ready).await.unwrap();
        let record = coordinator
            .required_submission(&ready.submission_id)
            .unwrap();
        assert_eq!(record.status, MessageSubmissionStatus::AwaitingRuntime);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn failed_runtime_without_pending_switch_fails_submission() {
        let db_path = temp_db_path("runtime-failed");
        let initial = selection("gpt-5");
        let desired = selection("gpt-5.2");
        let session_id = seed_session(&db_path, "runtime-failed", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: desired.clone(),
                effective: initial,
                status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
                session_revision: 0,
                selection_revision: 1,
                current_binding_id: None,
                activation_generation: 0,
                pending_switch_id: None,
                actionable_error: Some(
                    RuntimeSelectionActionableError::new(
                        "runtime_switch_configuration_unavailable",
                        "selected runtime could not be configured",
                        None,
                    )
                    .unwrap(),
                ),
            },
        );

        let error = coordinator
            .submit(request(&session_id, "runtime-failed", desired))
            .await
            .unwrap_err();
        assert_eq!(error.code, "runtime_switch_configuration_unavailable");
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn failed_current_runtime_with_binding_recovers_and_dispatches_on_new_submission() {
        let db_path = temp_db_path("runtime-failed-current-recover");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "runtime-failed-current-recover", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: initial.clone(),
                effective: initial.clone(),
                status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
                session_revision: 0,
                selection_revision: 1,
                current_binding_id: Some(RuntimeBindingId::new()),
                activation_generation: 1,
                pending_switch_id: None,
                actionable_error: Some(
                    RuntimeSelectionActionableError::new(
                        "timeline_decode_failed",
                        "previous refresh failed",
                        None,
                    )
                    .unwrap(),
                ),
            },
        );

        let items = coordinator
            .submit(request(&session_id, "recover-current", initial))
            .await
            .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn failed_current_runtime_recovery_failure_settles_submission_without_looping() {
        let db_path = temp_db_path("runtime-failed-current-stay-failed");
        let initial = selection("gpt-5");
        let session_id = seed_session(
            &db_path,
            "runtime-failed-current-stay-failed",
            initial.clone(),
        );
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        runtime.keep_failed_on_set.store(true, Ordering::SeqCst);
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: initial.clone(),
                effective: initial.clone(),
                status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
                session_revision: 0,
                selection_revision: 1,
                current_binding_id: Some(RuntimeBindingId::new()),
                activation_generation: 1,
                pending_switch_id: None,
                actionable_error: Some(
                    RuntimeSelectionActionableError::new(
                        "timeline_decode_failed",
                        "previous refresh failed",
                        None,
                    )
                    .unwrap(),
                ),
            },
        );

        let error = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.submit(request(
                &session_id,
                "recover-current-still-failed",
                initial.clone(),
            )),
        )
        .await
        .expect("failed recovery must settle without looping")
        .unwrap_err();
        assert_eq!(error.code, "timeline_decode_failed");
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);

        *runtime.set_desired_error.lock().unwrap() = Some(VibexError::process(
            "runtime_auth_source_refresh_failed",
            "refresh still failing",
        ));
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.submit(request(&session_id, "recover-current-error", initial)),
        )
        .await
        .expect("errored recovery must settle without looping")
        .unwrap_err();
        assert_eq!(error.code, "runtime_auth_source_refresh_failed");
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 2);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn failed_runtime_without_binding_self_heals_when_submission_targets_new_model() {
        let db_path = temp_db_path("runtime-failed-new-target-heals");
        let failed_target = selection("gemini-4-neon-medium");
        let mut replacement = selection("gemini-4-neon");
        replacement.reasoning_effort = Some("high".to_string());
        let session_id = seed_session(
            &db_path,
            "runtime-failed-new-target-heals",
            failed_target.clone(),
        );
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, failed_target.clone(), false);
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: failed_target.clone(),
                effective: failed_target,
                status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
                session_revision: 0,
                selection_revision: 1,
                current_binding_id: None,
                activation_generation: 0,
                pending_switch_id: None,
                actionable_error: Some(
                    RuntimeSelectionActionableError::new(
                        "runtime_switch_configuration_unavailable",
                        "acp_session_config_response_mismatch",
                        None,
                    )
                    .unwrap(),
                ),
            },
        );

        let items = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.submit(request(
                &session_id,
                "redelegate-new-target",
                replacement.clone(),
            )),
        )
        .await
        .expect("re-delegating with a new valid target must self-heal")
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        let settled = runtime
            .states
            .lock()
            .unwrap()
            .get(&session_id)
            .cloned()
            .unwrap();
        assert_eq!(settled.desired, replacement);
        assert_eq!(settled.effective, replacement);
        assert_eq!(settled.status, SessionRuntimeSelectionStatus::Ready);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn failed_runtime_switch_to_new_model_that_stays_failed_settles_without_looping() {
        let db_path = temp_db_path("runtime-failed-new-target-stay-failed");
        let failed_target = selection("gemini-4-neon-medium");
        let replacement = selection("gemini-4-neon");
        let session_id = seed_session(
            &db_path,
            "runtime-failed-new-target-stay-failed",
            failed_target.clone(),
        );
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, failed_target.clone(), false);
        runtime.keep_failed_on_set.store(true, Ordering::SeqCst);
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: failed_target.clone(),
                effective: failed_target,
                status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
                session_revision: 0,
                selection_revision: 1,
                current_binding_id: None,
                activation_generation: 0,
                pending_switch_id: None,
                actionable_error: Some(
                    RuntimeSelectionActionableError::new(
                        "runtime_switch_configuration_unavailable",
                        "selected runtime could not be configured",
                        None,
                    )
                    .unwrap(),
                ),
            },
        );

        let error = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.submit(request(&session_id, "redelegate-still-failed", replacement)),
        )
        .await
        .expect("failed switch to new target must settle without looping")
        .unwrap_err();
        assert_eq!(error.code, "runtime_switch_configuration_unavailable");
        assert_eq!(runtime.set_calls.load(Ordering::SeqCst), 1);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn a_failed_switch_reports_the_agents_own_refusal() {
        let db_path = temp_db_path("runtime-failed-with-reason");
        let initial = selection("gpt-5");
        let desired = selection("gpt-5.2");
        let session_id = seed_session(&db_path, "runtime-failed-with-reason", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let (submission, switch_id) = enqueue_with_committed_switch(
            &db_path,
            &session_id,
            "runtime-failed-with-reason",
            &desired,
        );
        {
            let conn = open_database(&db_path).unwrap();
            conn.execute(
                "UPDATE runtime_switches
                 SET status = 'failed', error_code = 'runtime_switch_configuration_unavailable',
                     error_detail_redacted = ?2
                 WHERE switch_id = ?1",
                rusqlite::params![
                    switch_id.as_str(),
                    "runtime_switch_configuration_unavailable:acp_rpc_error (model: session/set_config_option: Invalid params: unknown model: qwenwork/deepseek-flash)"
                ],
            )
            .unwrap();
        }
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: desired.clone(),
                effective: initial,
                status: SessionRuntimeSelectionStatus::FailedUsingPrevious,
                session_revision: 0,
                selection_revision: 1,
                current_binding_id: None,
                activation_generation: 0,
                pending_switch_id: None,
                actionable_error: Some(
                    RuntimeSelectionActionableError::new(
                        "runtime_switch_configuration_unavailable",
                        "The selected Agent runtime configuration is unavailable.",
                        None,
                    )
                    .unwrap(),
                ),
            },
        );

        tokio::time::timeout(
            Duration::from_secs(1),
            coordinator.drive_submission(&submission),
        )
        .await
        .expect("a failed switch must settle its submission")
        .unwrap();
        let record = coordinator
            .required_submission(&submission.submission_id)
            .unwrap();
        assert_eq!(record.status, MessageSubmissionStatus::Failed);
        assert_eq!(
            record.error_code.as_deref(),
            Some("runtime_switch_configuration_unavailable")
        );
        // "Message was not sent" is the same row for every cause; the Agent's
        // refusal is what names the model the Harness could not resolve.
        assert_eq!(
            record.error_detail_redacted.as_deref(),
            Some(
                "acp_rpc_error (model: session/set_config_option: Invalid params: unknown model: qwenwork/deepseek-flash)"
            )
        );
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn committed_switch_that_no_longer_matches_fails_without_waiting() {
        let db_path = temp_db_path("committed-runtime-diverged");
        let initial = selection("gpt-5");
        let desired = selection("gpt-5.1");
        let external = selection("gpt-5.2");
        let session_id = seed_session(&db_path, "committed-runtime-diverged", initial.clone());
        let (coordinator, runtime, dispatcher) = harness(&db_path, &session_id, initial, false);
        let (submission, _) = enqueue_with_committed_switch(
            &db_path,
            &session_id,
            "committed-runtime-diverged",
            &desired,
        );
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: external.clone(),
                effective: external,
                status: SessionRuntimeSelectionStatus::Ready,
                session_revision: 1,
                selection_revision: 2,
                current_binding_id: None,
                activation_generation: 1,
                pending_switch_id: None,
                actionable_error: None,
            },
        );

        tokio::time::timeout(
            Duration::from_secs(1),
            coordinator.drive_submission(&submission),
        )
        .await
        .expect("a committed but ineffective switch must not wait forever")
        .unwrap();
        let record = coordinator
            .required_submission(&submission.submission_id)
            .unwrap();
        assert_eq!(record.status, MessageSubmissionStatus::Failed);
        assert_eq!(
            record.error_code.as_deref(),
            Some("message_submission_runtime_changed_after_commit")
        );
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn committed_switch_settles_the_optional_controls_the_binding_dropped() {
        let db_path = temp_db_path("committed-runtime-settled");
        let initial = selection("gpt-5");
        let desired = SessionRuntimeSelection {
            reasoning_effort: Some("max".to_string()),
            ..selection("gpt-5.1")
        };
        // The Agent has no reasoning dimension for this Model, so the commit
        // drops the control the message named and keeps the route.
        let settled = selection("gpt-5.1");
        let session_id = seed_session(&db_path, "committed-runtime-settled", initial.clone());
        let (coordinator, runtime, dispatcher) = harness(&db_path, &session_id, initial, false);
        let (submission, _switch_id, target_binding_id) = enqueue_with_committed_switch_and_target(
            &db_path,
            &session_id,
            "committed-runtime-settled",
            &desired,
        );
        runtime.states.lock().unwrap().insert(
            session_id.clone(),
            AgentSessionRuntimeSelectionState {
                desired: settled.clone(),
                effective: settled.clone(),
                status: SessionRuntimeSelectionStatus::Ready,
                session_revision: 1,
                selection_revision: 2,
                current_binding_id: Some(target_binding_id),
                activation_generation: 1,
                pending_switch_id: None,
                actionable_error: None,
            },
        );

        tokio::time::timeout(
            Duration::from_secs(1),
            coordinator.drive_submission(&submission),
        )
        .await
        .expect("a converged switch must release its submission")
        .unwrap();

        let ready = coordinator
            .required_submission(&submission.submission_id)
            .unwrap();
        assert_eq!(
            ready.status,
            MessageSubmissionStatus::ReadyToDispatch,
            "a control the Agent dropped is not a different runtime"
        );
        assert_eq!(ready.desired_runtime_selection, settled);
        let payload = {
            let conn = open_database(&db_path).unwrap();
            MessageSubmissionRepository::get_payload(&conn, &submission.submission_id)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            payload.request.desired_runtime, settled,
            "the durable payload must name the runtime that will answer"
        );
        assert_eq!(payload.request.reasoning_effort, None);

        coordinator.drive_submission(&ready).await.unwrap();
        let completed = coordinator
            .required_submission(&submission.submission_id)
            .unwrap();
        assert_eq!(completed.status, MessageSubmissionStatus::Completed);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn committed_switch_rechecks_selection_after_stale_snapshot() {
        let db_path = temp_db_path("committed-runtime-converged");
        let initial = selection("gpt-5");
        let desired = selection("gpt-5.1");
        let session_id = seed_session(&db_path, "committed-runtime-converged", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let (submission, switch_id) = enqueue_with_committed_switch(
            &db_path,
            &session_id,
            "committed-runtime-converged",
            &desired,
        );
        let ready = AgentSessionRuntimeSelectionState {
            desired: desired.clone(),
            effective: desired.clone(),
            status: SessionRuntimeSelectionStatus::Ready,
            session_revision: 1,
            selection_revision: 1,
            current_binding_id: None,
            activation_generation: 1,
            pending_switch_id: None,
            actionable_error: None,
        };
        runtime
            .states
            .lock()
            .unwrap()
            .insert(session_id.clone(), ready.clone());
        runtime.scripted_reads.lock().unwrap().insert(
            session_id.clone(),
            VecDeque::from([
                AgentSessionRuntimeSelectionState {
                    desired: desired.clone(),
                    effective: initial,
                    status: SessionRuntimeSelectionStatus::Preparing,
                    session_revision: 0,
                    selection_revision: 1,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: Some(switch_id),
                    actionable_error: None,
                },
                ready,
            ]),
        );

        coordinator.drive_submission(&submission).await.unwrap();
        let ready_submission = coordinator
            .required_submission(&submission.submission_id)
            .unwrap();
        assert_eq!(
            ready_submission.status,
            MessageSubmissionStatus::ReadyToDispatch
        );
        assert!(ready_submission.error_code.is_none());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);

        coordinator
            .drive_submission(&ready_submission)
            .await
            .unwrap();
        let completed = coordinator
            .required_submission(&submission.submission_id)
            .unwrap();
        assert_eq!(completed.status, MessageSubmissionStatus::Completed);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn pre_dispatch_errors_fail_without_claiming_ambiguous_delivery() {
        const SENSITIVE_SENTINEL: &str = "prompt-secret-SHOULD-NOT-PERSIST";

        let db_path = temp_db_path("pre-dispatch-redaction");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "pre-dispatch-redaction", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        *dispatcher.failure_message.lock().unwrap() = Some(format!(
            "provider echoed sensitive input: {SENSITIVE_SENTINEL}"
        ));

        let error = coordinator
            .submit(request(
                &session_id,
                "pre-dispatch-provider-error",
                initial.clone(),
            ))
            .await
            .unwrap_err();
        assert_eq!(error.code, "mock_dispatch_failed");
        let state = coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id: session_id.clone(),
                message_idempotency_key: "pre-dispatch-provider-error".to_string(),
            })
            .unwrap();
        assert_eq!(state.status, MessageSubmissionStatus::Failed);
        assert_eq!(
            state.error_detail_redacted.as_deref(),
            Some(PRE_DISPATCH_ERROR_DETAIL)
        );
        // The prompt never reached the provider, so no delivery boundary is
        // recorded for pre-dispatch failures.
        assert!(state.dispatched_at_ms.is_none());
        assert!(!format!("{state:?}").contains(SENSITIVE_SENTINEL));
        let conn = open_database(&db_path).unwrap();
        assert_eq!(
            TimelineRepository::latest_sequence(&conn, &session_id).unwrap(),
            0
        );
        drop(conn);

        let terminalized = {
            let mut conn = open_database(&db_path).unwrap();
            let record = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &request(&session_id, "ambiguous-drive-error", initial),
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &record.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            MessageSubmissionRepository::mark_about_to_prompt(&conn, &record.submission_id)
                .unwrap();
            record
        };
        coordinator.terminalize_drive_error(
            &terminalized.submission_id,
            &VibexError::provider(
                "mock_terminalize_failed",
                format!("another provider error: {SENSITIVE_SENTINEL}"),
            ),
        );
        let record = coordinator
            .required_submission(&terminalized.submission_id)
            .unwrap();
        assert_eq!(
            record.status,
            MessageSubmissionStatus::AmbiguousPromptDispatch
        );
        assert_eq!(
            record.error_detail_redacted.as_deref(),
            Some(AMBIGUOUS_PROMPT_ERROR_DETAIL)
        );
        assert!(!format!("{:?}", record.state()).contains(SENSITIVE_SENTINEL));
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn persisted_agent_output_completes_submission_after_dispatch_error() {
        let db_path = temp_db_path("output-before-dispatch-error");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "output-before-dispatch-error", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        dispatcher.fail_after_output.store(true, Ordering::SeqCst);
        *dispatcher.failure_message.lock().unwrap() =
            Some("turn cleanup failed after output".to_string());

        let items = coordinator
            .submit(request(
                &session_id,
                "output-before-dispatch-error",
                initial,
            ))
            .await
            .unwrap();

        assert_eq!(items.len(), 3);
        assert!(items.iter().any(|item| {
            matches!(
                &item.payload,
                TimelinePayload::AgentMessage(message)
                    if message.text == "completed" && message.is_final
            )
        }));
        let state = coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id,
                message_idempotency_key: "output-before-dispatch-error".to_string(),
            })
            .unwrap();
        assert_eq!(state.status, MessageSubmissionStatus::Completed);
        assert!(state.error_code.is_none());
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn exhausted_retry_and_terminal_error_do_not_complete_a_submission() {
        let db_path = temp_db_path("retry-exhausted-dispatch-error");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "retry-exhausted-dispatch-error", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        dispatcher
            .fail_after_exhausted_retry
            .store(true, Ordering::SeqCst);
        *dispatcher.failure_message.lock().unwrap() =
            Some("turn cleanup failed after retry exhaustion".to_string());

        let error = coordinator
            .submit(request(
                &session_id,
                "retry-exhausted-dispatch-error",
                initial,
            ))
            .await
            .unwrap_err();
        assert_eq!(error.code, "provider_retry_exhausted");
        let state = coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id,
                message_idempotency_key: "retry-exhausted-dispatch-error".to_string(),
            })
            .unwrap();
        assert_eq!(state.status, MessageSubmissionStatus::Failed);
        assert_eq!(
            state.error_code.as_deref(),
            Some("provider_retry_exhausted")
        );
        // The retry schedule was exhausted after the prompt was dispatched, so
        // the delivery boundary must be recorded even though the turn failed.
        assert!(state.dispatched_at_ms.is_some());

        cleanup_db(db_path);
    }

    #[test]
    fn submission_query_validates_idempotency_key() {
        let db_path = temp_db_path("query-key-validation");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "query-key-validation", initial.clone());
        let (coordinator, _runtime, _dispatcher) = harness(&db_path, &session_id, initial, false);

        let empty = coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id: session_id.clone(),
                message_idempotency_key: "   ".to_string(),
            })
            .unwrap_err();
        assert_eq!(empty.code, "message_submission_idempotency_key_required");
        let oversized = coordinator
            .get_submission(&GetMessageSubmissionRequest {
                session_id,
                message_idempotency_key: "x".repeat(MAX_MESSAGE_IDEMPOTENCY_KEY_LEN + 1),
            })
            .unwrap_err();
        assert_eq!(oversized.code, "message_submission_idempotency_key_invalid");
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn startup_marks_about_to_prompt_ambiguous_without_redispatch() {
        let db_path = temp_db_path("ambiguous");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "ambiguous", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let submission_id = {
            let mut conn = open_database(&db_path).unwrap();
            let record = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &request(&session_id, "ambiguous-key", initial),
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &record.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            MessageSubmissionRepository::mark_about_to_prompt(&conn, &record.submission_id)
                .unwrap();
            record.submission_id
        };

        let report = coordinator.reconcile_on_startup().unwrap();
        let conn = open_database(&db_path).unwrap();
        let record = MessageSubmissionRepository::get(&conn, &submission_id)
            .unwrap()
            .unwrap();
        assert_eq!(report.ambiguous, 1);
        assert_eq!(
            record.status,
            MessageSubmissionStatus::AmbiguousPromptDispatch
        );
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn pre_dispatch_drive_error_preserves_bounded_rpc_message_diagnostic() {
        let db_path = temp_db_path("pre-dispatch-rpc-message");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "pre-dispatch-rpc-message", initial.clone());
        let (coordinator, _runtime, _dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let submission_id = {
            let mut conn = open_database(&db_path).unwrap();
            let record = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &request(&session_id, "restore-transient-key", initial),
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &record.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            record.submission_id
        };

        coordinator.terminalize_drive_error(
            &submission_id,
            &VibexError::provider(
                "acp_restore_transient_failure",
                "Session restore failed due to a temporary network or runtime error",
            )
            .with_diagnostic(
                "rpcMessage",
                "Internal error: Network connection failed to CCPA API:\nEOF occurred in violation of protocol (_ssl.c:1105)",
            ),
        );

        let record = coordinator.required_submission(&submission_id).unwrap();
        assert_eq!(record.status, MessageSubmissionStatus::Failed);
        assert_eq!(
            record.error_code.as_deref(),
            Some("acp_restore_transient_failure")
        );
        assert_eq!(
            record.error_detail_redacted.as_deref(),
            Some(
                "Internal error: Network connection failed to CCPA API: EOF occurred in violation of protocol (_ssl.c:1105)"
            )
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn prepare_submission_emits_live_events_and_lists_pending_until_settled() {
        let db_path = temp_db_path("pending-live-events");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "pending live events", initial.clone());
        {
            let mut conn = open_database(&db_path).unwrap();
            TimelineRepository::append(
                &mut conn,
                &session_id,
                TimelineSource::System,
                TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                    level: vibex_core::SystemNoticeLevel::Info,
                    message: vibex_core::SESSION_INITIALIZING_NOTICE.to_string(),
                }),
                None,
                None,
                TimelineRedactionState::None,
            )
            .unwrap();
        }
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let mut events = coordinator.subscribe_events();

        let mut req = request(&session_id, "mobile-first-turn", initial);
        req.text = "Build mobile timeline".to_string();
        let submission_id = coordinator.prepare_submission(req).unwrap();

        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Queued(pending) => {
                assert_eq!(pending.submission_id, submission_id);
                assert_eq!(pending.session_id, session_id);
                assert_eq!(pending.message_idempotency_key, "mobile-first-turn");
                assert_eq!(pending.after_sequence, 1);
                assert_eq!(pending.text, "Build mobile timeline");
            }
            other => panic!("expected Queued live event, got {other:?}"),
        }

        let listed = coordinator.list_pending_submissions().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].submission_id, submission_id);
        assert_eq!(listed[0].after_sequence, 1);
        assert_eq!(listed[0].text, "Build mobile timeline");

        let items = coordinator
            .wait_for_submission(&submission_id)
            .await
            .unwrap();
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(items.len(), 2);

        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Settled {
                submission_id: settled_id,
                session_id: settled_session,
                message_idempotency_key,
                status,
            } => {
                assert_eq!(settled_id, submission_id);
                assert_eq!(settled_session, session_id);
                assert_eq!(message_idempotency_key, "mobile-first-turn");
                assert_eq!(status, MessageSubmissionStatus::Completed);
            }
            other => panic!("expected Settled live event, got {other:?}"),
        }

        assert!(coordinator.list_pending_submissions().unwrap().is_empty());
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn submit_until_dispatched_returns_once_prompt_persisted_while_turn_is_still_running() {
        struct GatedPromptDispatcher {
            db_path: PathBuf,
            coordinator: Mutex<Option<Weak<MessageSubmissionCoordinator>>>,
            release_turn: Arc<Notify>,
        }

        #[async_trait]
        impl MessageDispatchExecutor for GatedPromptDispatcher {
            async fn dispatch_message(
                &self,
                submission_id: MessageSubmissionId,
                request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                let mut conn = open_database(&self.db_path)?;
                let user = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: request.text,
                        attachments: request.attachments,
                        ..Default::default()
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                drop(conn);
                if let Some(coordinator) = self
                    .coordinator
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(Weak::upgrade)
                {
                    coordinator.notify_prompt_persisted(&submission_id, vec![user.clone()]);
                }
                self.release_turn.notified().await;
                let mut conn = open_database(&self.db_path)?;
                let reply = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "finished after long turn".to_string(),
                        is_final: true,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                Ok(vec![user, reply])
            }
        }

        let db_path = temp_db_path("submit-until-dispatched");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "until dispatched", initial.clone());
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.clone(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let release_turn = Arc::new(Notify::new());
        let dispatcher = Arc::new(GatedPromptDispatcher {
            db_path: db_path.clone(),
            coordinator: Mutex::new(None),
            release_turn: release_turn.clone(),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                &db_path,
                runtime,
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig::default(),
            )
            .unwrap(),
        );
        *dispatcher.coordinator.lock().unwrap() = Some(Arc::downgrade(&coordinator));

        let mut req = request(&session_id, "long-running-remote-turn", initial);
        req.text = "Take more than two minutes".to_string();
        let submission_id = coordinator.prepare_submission(req).unwrap();

        let dispatched_items = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.wait_until_dispatched(&submission_id),
        )
        .await
        .expect("wait_until_dispatched must not wait for slow provider completion")
        .unwrap();
        assert_eq!(dispatched_items.len(), 1);
        assert!(matches!(
            dispatched_items[0].payload,
            TimelinePayload::UserMessage(_)
        ));
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::AboutToPrompt
        );

        release_turn.notify_one();
        let completed_items = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.wait_for_submission(&submission_id),
        )
        .await
        .expect("released turn should finish")
        .unwrap();
        assert_eq!(completed_items.len(), 2);
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::Completed
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn submit_until_dispatched_propagates_pre_dispatch_failure_synchronously() {
        let db_path = temp_db_path("submit-until-dispatched-pre-fail");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "until dispatched pre-fail", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        *dispatcher.failure_message.lock().unwrap() = Some("provider auth rejected".to_string());

        let err = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.submit_until_dispatched(request(&session_id, "pre-fail-key", initial)),
        )
        .await
        .expect("pre-dispatch error must resolve immediately")
        .unwrap_err();
        assert_eq!(err.code, "mock_dispatch_failed");
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn queued_followup_delegated_submission_waits_for_active_turn_and_preserves_provenance() {
        struct TwoTurnGatedDispatcher {
            db_path: PathBuf,
            coordinator: Mutex<Option<Weak<MessageSubmissionCoordinator>>>,
            first_turn_started: Arc<Notify>,
            release_first_turn: Arc<Notify>,
            dispatched_turns: AtomicUsize,
        }

        #[async_trait]
        impl MessageDispatchExecutor for TwoTurnGatedDispatcher {
            async fn dispatch_message(
                &self,
                submission_id: MessageSubmissionId,
                request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                let turn_number = self.dispatched_turns.fetch_add(1, Ordering::SeqCst) + 1;
                let mut conn = open_database(&self.db_path)?;
                SessionRepository::update_state(
                    &conn,
                    &request.session_id,
                    AgentSessionState::Running,
                )?;
                let user = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: request.text,
                        attachments: request.attachments,
                        delivery: request.delivery,
                        provenance: request.provenance,
                        mentions: request.mentions,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                drop(conn);
                if let Some(coordinator) = self
                    .coordinator
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(Weak::upgrade)
                {
                    coordinator.notify_prompt_persisted(&submission_id, vec![user.clone()]);
                }
                if turn_number == 1 {
                    self.first_turn_started.notify_one();
                    self.release_first_turn.notified().await;
                }
                let mut conn = open_database(&self.db_path)?;
                let reply = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: format!("finished turn {turn_number}"),
                        is_final: true,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                SessionRepository::update_state(
                    &conn,
                    &request.session_id,
                    AgentSessionState::Idle,
                )?;
                Ok(vec![user, reply])
            }
        }

        let db_path = temp_db_path("delegated-followup-queue-promotion");
        let initial = selection("gpt-5");
        let parent_session_id = seed_session(&db_path, "bot parent session", initial.clone());
        let session_id = seed_session(&db_path, "delegated child session", initial.clone());
        let bot_id = vibex_core::BotId::new();
        {
            let conn = open_database(&db_path).unwrap();
            vibex_db::SessionOwnershipRepository::upsert(
                &conn,
                &session_id,
                &parent_session_id,
                None,
            )
            .unwrap();
            for (op_tag, tool, key) in [
                ("operation_turn1", "vibex_delegate", "op-key-1"),
                ("operation_turn2", "vibex_send_message", "op-key-2"),
            ] {
                let op_id = vibex_core::VibexOperationId::parse(op_tag).unwrap();
                let op = vibex_core::VibexUseOperation {
                    id: op_id.clone(),
                    operation_ref: vibex_core::VibexUseRef::operation(&op_id),
                    authority: "test-authority".to_string(),
                    actor_key: parent_session_id.as_str().to_string(),
                    tool: tool.to_string(),
                    caller_key: key.to_string(),
                    payload_fingerprint: key.to_string(),
                    state: vibex_core::VibexUseOperationState::Accepted,
                    error_code: None,
                    error_message: None,
                    retryable: false,
                    resources: Vec::new(),
                    checkpoint: std::collections::BTreeMap::new(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                };
                vibex_db::VibexUseOperationRepository::reserve(&conn, &op, key).unwrap();
            }
        }
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.clone(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let first_turn_started = Arc::new(Notify::new());
        let release_first_turn = Arc::new(Notify::new());
        let dispatcher = Arc::new(TwoTurnGatedDispatcher {
            db_path: db_path.clone(),
            coordinator: Mutex::new(None),
            first_turn_started: first_turn_started.clone(),
            release_first_turn: release_first_turn.clone(),
            dispatched_turns: AtomicUsize::new(0),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                &db_path,
                runtime,
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig::default(),
            )
            .unwrap(),
        );
        *dispatcher.coordinator.lock().unwrap() = Some(Arc::downgrade(&coordinator));
        let mut events = coordinator.subscribe_events();

        let delegated_provenance = |op_tag: &str| vibex_core::MessageProvenance::DelegatedInput {
            actor_session_ref: vibex_core::VibexUseRef::session(&parent_session_id),
            task_ref: None,
            operation_ref: vibex_core::VibexUseRef::operation(
                &vibex_core::VibexOperationId::parse(op_tag).unwrap(),
            ),
            actor_bot_id: Some(bot_id.clone()),
            actor_bot_name: Some("方方".to_string()),
        };

        // Turn 1: initial delegated prompt on idle session announces Queued with provenance.
        let mut turn1_req = request(&session_id, "delegated-turn-1", initial.clone());
        turn1_req.text = "Initial delegated task".to_string();
        turn1_req.provenance = delegated_provenance("operation_turn1");
        let turn1_id = coordinator.prepare_submission(turn1_req).unwrap();

        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Queued(pending) => {
                assert_eq!(pending.submission_id, turn1_id);
                assert_eq!(pending.provenance, delegated_provenance("operation_turn1"));
            }
            other => panic!("expected Queued for turn 1, got {other:?}"),
        }

        // Start executing Turn 1 and wait until it is actively running.
        let coordinator_turn1 = coordinator.clone();
        let turn1_wait_id = turn1_id.clone();
        let turn1_handle =
            tokio::spawn(
                async move { coordinator_turn1.wait_for_submission(&turn1_wait_id).await },
            );
        tokio::time::timeout(Duration::from_secs(2), first_turn_started.notified())
            .await
            .expect("turn 1 should enter dispatch");

        // Turn 2: follow-up sent via vibex_send_message while Turn 1 is still running.
        let mut turn2_req = request(&session_id, "delegated-turn-2", initial);
        turn2_req.text = "Follow-up delegated prompt".to_string();
        turn2_req.provenance = delegated_provenance("operation_turn2");
        let turn2_id = coordinator.prepare_submission(turn2_req).unwrap();

        // Queued Turn 2 MUST NOT emit a premature Queued live event or appear in
        // list_pending_submissions() while Turn 1 is still executing.
        assert!(
            matches!(
                events.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "queued follow-up turn must not emit Queued while prior turn is running"
        );
        assert!(
            coordinator.list_pending_submissions().unwrap().is_empty(),
            "queued follow-up turn must not be listed as active pending while prior turn is running"
        );

        // Release Turn 1 and wait for both turns to complete.
        release_first_turn.notify_one();
        let turn1_items = tokio::time::timeout(Duration::from_secs(2), turn1_handle)
            .await
            .expect("turn 1 task should finish")
            .unwrap()
            .unwrap();
        let turn1_end_sequence = turn1_items.last().unwrap().sequence;
        let turn2_items = tokio::time::timeout(
            Duration::from_secs(2),
            coordinator.wait_for_submission(&turn2_id),
        )
        .await
        .expect("turn 2 should promote and finish")
        .unwrap();

        // Turn 2's persisted timeline UserMessage must preserve DelegatedInput provenance.
        match &turn2_items[0].payload {
            TimelinePayload::UserMessage(msg) => {
                assert_eq!(msg.text, "Follow-up delegated prompt");
                assert_eq!(msg.provenance, delegated_provenance("operation_turn2"));
            }
            other => panic!("expected UserMessage for turn 2, got {other:?}"),
        }

        // Verify live event ordering: Settled(turn1) -> Queued(turn2 with provenance & updated
        // after_sequence) -> Settled(turn2).
        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Settled {
                submission_id,
                status,
                ..
            } => {
                assert_eq!(submission_id, turn1_id);
                assert_eq!(status, MessageSubmissionStatus::Completed);
            }
            other => panic!("expected Settled for turn 1, got {other:?}"),
        }
        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Queued(pending) => {
                assert_eq!(pending.submission_id, turn2_id);
                assert_eq!(pending.text, "Follow-up delegated prompt");
                assert!(
                    pending.after_sequence >= turn1_end_sequence,
                    "promoted turn 2 must anchor after turn 1's sequence"
                );
                assert_eq!(pending.provenance, delegated_provenance("operation_turn2"));
            }
            other => panic!("expected promoted Queued for turn 2, got {other:?}"),
        }
        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Settled {
                submission_id,
                status,
                ..
            } => {
                assert_eq!(submission_id, turn2_id);
                assert_eq!(status, MessageSubmissionStatus::Completed);
            }
            other => panic!("expected Settled for turn 2, got {other:?}"),
        }
        assert!(coordinator.list_pending_submissions().unwrap().is_empty());
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn queued_submission_behind_awaiting_runtime_head_is_not_announced_or_listed() {
        let db_path = temp_db_path("queued-behind-awaiting-runtime");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "queued behind head", initial.clone());
        let (coordinator, _runtime, _dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let mut events = coordinator.subscribe_events();

        let mut req1 = request(&session_id, "head-turn", initial.clone());
        req1.text = "Head turn".to_string();
        let sub1 = coordinator.prepare_submission(req1).unwrap();

        match events.try_recv().unwrap() {
            MessageSubmissionLiveEvent::Queued(pending) => {
                assert_eq!(pending.submission_id, sub1);
            }
            other => panic!("expected Queued for head turn, got {other:?}"),
        }

        let mut req2 = request(&session_id, "second-turn", initial);
        req2.text = "Queued second turn".to_string();
        let _sub2 = coordinator.prepare_submission(req2).unwrap();

        assert!(
            matches!(
                events.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "second submission queued behind head AwaitingRuntime must not emit Queued"
        );
        let listed = coordinator.list_pending_submissions().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].submission_id, sub1);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn pre_dispatch_admission_conflict_is_not_misclassified_as_ambiguous_when_timeline_advances()
     {
        enum Mode {
            AlreadyRunningAfterUnrelatedTurnOutput,
            GenericPreDispatchErrorAfterUnrelatedTurnOutput,
            ErrorAfterPersistingMatchingUserMessage,
        }

        struct ScriptedErrorDispatcher {
            db_path: PathBuf,
            mode: Mutex<Mode>,
        }

        #[async_trait]
        impl MessageDispatchExecutor for ScriptedErrorDispatcher {
            async fn dispatch_message(
                &self,
                _submission_id: MessageSubmissionId,
                request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                let mut conn = open_database(&self.db_path)?;
                let mode = self.mode.lock().unwrap();
                match *mode {
                    Mode::AlreadyRunningAfterUnrelatedTurnOutput => {
                        // Simulate a concurrent turn (e.g. `continue_turn`)
                        // advancing the session timeline before this send fails
                        // pre-dispatch admission.
                        TimelineRepository::append(
                            &mut conn,
                            &request.session_id,
                            TimelineSource::Agent,
                            TimelinePayload::AgentMessage(AgentMessagePayload {
                                text: "output from concurrent continue_turn".to_string(),
                                is_final: true,
                            }),
                            None,
                            None,
                            TimelineRedactionState::None,
                        )?;
                        Err(VibexError::conflict(
                            "agent_turn_already_running",
                            "another turn is already running in this session",
                        ))
                    }
                    Mode::GenericPreDispatchErrorAfterUnrelatedTurnOutput => {
                        TimelineRepository::append(
                            &mut conn,
                            &request.session_id,
                            TimelineSource::System,
                            TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                                level: vibex_core::SystemNoticeLevel::Info,
                                message: "unrelated session notice".to_string(),
                            }),
                            None,
                            None,
                            TimelineRedactionState::None,
                        )?;
                        Err(VibexError::provider(
                            "provider_disconnected",
                            "provider closed before user message was persisted",
                        ))
                    }
                    Mode::ErrorAfterPersistingMatchingUserMessage => {
                        TimelineRepository::append(
                            &mut conn,
                            &request.session_id,
                            TimelineSource::User,
                            TimelinePayload::UserMessage(UserMessagePayload {
                                text: request.text,
                                attachments: request.attachments,
                                ..Default::default()
                            }),
                            request.correlation_id.as_ref(),
                            None,
                            TimelineRedactionState::None,
                        )?;
                        Err(VibexError::provider(
                            "provider_disconnected",
                            "connection dropped after prompt submission",
                        ))
                    }
                }
            }
        }

        let db_path = temp_db_path("pre-dispatch-conflict-not-ambiguous");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "pre-dispatch classification", initial.clone());
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.clone(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let dispatcher = Arc::new(ScriptedErrorDispatcher {
            db_path: db_path.clone(),
            mode: Mutex::new(Mode::AlreadyRunningAfterUnrelatedTurnOutput),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                &db_path,
                runtime,
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig {
                    poll_interval: Duration::from_millis(2),
                    fallback_poll_interval: Duration::from_millis(2),
                },
            )
            .unwrap(),
        );

        let sub1 = coordinator
            .prepare_submission(request(
                &session_id,
                "conflict-after-other-turn",
                initial.clone(),
            ))
            .unwrap();
        let err1 = coordinator.wait_for_submission(&sub1).await.unwrap_err();
        assert_eq!(err1.code, "agent_turn_already_running");
        let rec1 = coordinator.get_submission_by_id(&sub1).unwrap();
        assert_eq!(rec1.status, MessageSubmissionStatus::Failed);
        assert_eq!(
            rec1.error_code.as_deref(),
            Some("agent_turn_already_running")
        );
        assert!(rec1.dispatched_at_ms.is_none());

        *dispatcher.mode.lock().unwrap() = Mode::GenericPreDispatchErrorAfterUnrelatedTurnOutput;
        let sub2 = coordinator
            .prepare_submission(request(
                &session_id,
                "generic-pre-dispatch-err",
                initial.clone(),
            ))
            .unwrap();
        let err2 = coordinator.wait_for_submission(&sub2).await.unwrap_err();
        assert_eq!(err2.code, "provider_disconnected");
        let rec2 = coordinator.get_submission_by_id(&sub2).unwrap();
        assert_eq!(rec2.status, MessageSubmissionStatus::Failed);
        assert_eq!(rec2.error_code.as_deref(), Some("provider_disconnected"));
        assert!(rec2.dispatched_at_ms.is_none());

        *dispatcher.mode.lock().unwrap() = Mode::ErrorAfterPersistingMatchingUserMessage;
        let sub3 = coordinator
            .prepare_submission(request(&session_id, "true-ambiguous-after-user", initial))
            .unwrap();
        let err3 = coordinator.wait_for_submission(&sub3).await.unwrap_err();
        assert_eq!(err3.code, "message_submission_prompt_dispatch_ambiguous");
        let rec3 = coordinator.get_submission_by_id(&sub3).unwrap();
        assert_eq!(
            rec3.status,
            MessageSubmissionStatus::AmbiguousPromptDispatch
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn queued_submission_waits_for_blocking_active_turn_and_dispatches_after_settlement() {
        struct ActiveTurnBlockingDispatcher {
            db_path: PathBuf,
            active_turn: AtomicBool,
            settled: Notify,
            wait_entered: Notify,
            calls: AtomicUsize,
        }

        #[async_trait]
        impl MessageDispatchExecutor for ActiveTurnBlockingDispatcher {
            fn has_blocking_active_turn(&self, _session_id: &VibexSessionId) -> bool {
                self.active_turn.load(Ordering::SeqCst)
            }

            async fn wait_for_blocking_active_turn(
                &self,
                _session_id: &VibexSessionId,
                max_wait: Duration,
            ) -> bool {
                if !self.active_turn.load(Ordering::SeqCst) {
                    return true;
                }
                let notified = self.settled.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                self.wait_entered.notify_waiters();
                if !self.active_turn.load(Ordering::SeqCst) {
                    return true;
                }
                let _ = tokio::time::timeout(max_wait, notified).await;
                !self.active_turn.load(Ordering::SeqCst)
            }

            async fn dispatch_message(
                &self,
                _submission_id: MessageSubmissionId,
                request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                assert!(
                    !self.active_turn.load(Ordering::SeqCst),
                    "queued submission must not dispatch while an unqueued turn is still active"
                );
                self.calls.fetch_add(1, Ordering::SeqCst);
                let mut conn = open_database(&self.db_path)?;
                let user = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: request.text,
                        attachments: request.attachments,
                        ..Default::default()
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                let reply = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "dispatched after continue_turn settled".to_string(),
                        is_final: true,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                Ok(vec![user, reply])
            }
        }

        let db_path = temp_db_path("wait-blocking-active-turn");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "blocking active turn", initial.clone());
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.clone(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let dispatcher = Arc::new(ActiveTurnBlockingDispatcher {
            db_path: db_path.clone(),
            active_turn: AtomicBool::new(true),
            settled: Notify::new(),
            wait_entered: Notify::new(),
            calls: AtomicUsize::new(0),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                &db_path,
                runtime,
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig {
                    poll_interval: Duration::from_millis(10),
                    fallback_poll_interval: Duration::from_millis(50),
                },
            )
            .unwrap(),
        );

        let wait_entered = dispatcher.wait_entered.notified();
        tokio::pin!(wait_entered);
        wait_entered.as_mut().enable();

        let submission_id = coordinator
            .prepare_submission(request(&session_id, "queued-behind-continue", initial))
            .unwrap();
        let wait_handle = {
            let coordinator = coordinator.clone();
            let submission_id = submission_id.clone();
            tokio::spawn(async move { coordinator.wait_for_submission(&submission_id).await })
        };

        tokio::time::timeout(Duration::from_secs(2), wait_entered)
            .await
            .expect("dispatcher should enter active-turn wait loop");
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::ReadyToDispatch
        );

        // Waiting for a non-queued turn must not hold the session admission
        // lock, otherwise `vibex_interrupt` would deadlock trying to pause
        // dispatch for the same session.
        let pause_guard = tokio::time::timeout(
            Duration::from_secs(1),
            coordinator.pause_session_dispatch(&session_id),
        )
        .await
        .expect("pause_session_dispatch must not deadlock while waiting on active turn")
        .unwrap();
        drop(pause_guard);

        dispatcher.active_turn.store(false, Ordering::SeqCst);
        dispatcher.settled.notify_waiters();

        let items = tokio::time::timeout(Duration::from_secs(2), wait_handle)
            .await
            .expect("queued submission should dispatch once active turn settles")
            .unwrap()
            .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::Completed
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn queued_submission_waiting_for_blocking_active_turn_cancels_promptly() {
        struct PersistentActiveTurnDispatcher {
            wait_entered: Notify,
            calls: AtomicUsize,
        }

        #[async_trait]
        impl MessageDispatchExecutor for PersistentActiveTurnDispatcher {
            fn has_blocking_active_turn(&self, _session_id: &VibexSessionId) -> bool {
                true
            }

            async fn wait_for_blocking_active_turn(
                &self,
                _session_id: &VibexSessionId,
                max_wait: Duration,
            ) -> bool {
                self.wait_entered.notify_waiters();
                tokio::time::sleep(max_wait).await;
                false
            }

            async fn dispatch_message(
                &self,
                _submission_id: MessageSubmissionId,
                _request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                unreachable!("cancelled submission must never dispatch")
            }
        }

        let db_path = temp_db_path("cancel-while-waiting-active-turn");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "cancel waiting turn", initial.clone());
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.clone(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let dispatcher = Arc::new(PersistentActiveTurnDispatcher {
            wait_entered: Notify::new(),
            calls: AtomicUsize::new(0),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                &db_path,
                runtime,
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig {
                    poll_interval: Duration::from_millis(10),
                    fallback_poll_interval: Duration::from_secs(10),
                },
            )
            .unwrap(),
        );

        let wait_entered = dispatcher.wait_entered.notified();
        tokio::pin!(wait_entered);
        wait_entered.as_mut().enable();

        let submission_id = coordinator
            .prepare_submission(request(&session_id, "cancel-while-waiting", initial))
            .unwrap();
        let wait_handle = {
            let coordinator = coordinator.clone();
            let submission_id = submission_id.clone();
            tokio::spawn(async move { coordinator.wait_for_submission(&submission_id).await })
        };

        tokio::time::timeout(Duration::from_secs(2), wait_entered)
            .await
            .expect("dispatcher should enter active-turn wait loop");

        let mut conn = open_database(&db_path).unwrap();
        let cancelled =
            MessageSubmissionRepository::cancel_before_dispatch_for_session(&mut conn, &session_id)
                .unwrap();
        assert_eq!(cancelled.len(), 1);
        coordinator.notify_progress();

        let err = tokio::time::timeout(Duration::from_secs(2), wait_handle)
            .await
            .expect("cancellation must wake waiting submission promptly")
            .unwrap()
            .unwrap_err();
        assert_eq!(err.code, "message_submission_interrupted_before_dispatch");
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            coordinator
                .get_submission_by_id(&submission_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::Cancelled
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn dispatch_re_awaits_and_normalizes_when_materialization_settles_optional_control() {
        struct SettlingLifecycleBackend {
            runtime: Arc<MockRuntimeSelection>,
            settled_selection: SessionRuntimeSelection,
            materialized_once: AtomicBool,
            process_id: vibex_core::RuntimeProcessId,
            binding_id: RuntimeBindingId,
        }

        impl SettlingLifecycleBackend {
            fn attachment(&self) -> vibex_core::RuntimeAttachmentSnapshot {
                vibex_core::RuntimeAttachmentSnapshot {
                    binding_id: self.binding_id.clone(),
                    process_id: self.process_id.clone(),
                    activation_generation: 2,
                    status: vibex_core::RuntimeAttachmentStatus::Ready,
                    last_event_sequence: 0,
                    current_model: None,
                    current_mode: None,
                    config_options: Vec::new(),
                    active_message: None,
                    active_tool_calls: Vec::new(),
                    pending_permissions: Vec::new(),
                    active_terminal_count: 0,
                    active_background_work_count: 0,
                    lease_counts: vibex_core::RuntimeLeaseRoleCounts::default(),
                    usage: None,
                }
            }
        }

        #[async_trait]
        impl crate::runtime_lifecycle::RuntimeLifecycleBackend for SettlingLifecycleBackend {
            fn snapshot(
                &self,
                _session_id: &VibexSessionId,
            ) -> VibexResult<crate::runtime_lifecycle::RuntimeBackendSnapshot> {
                if self.materialized_once.load(Ordering::SeqCst) {
                    Ok(crate::runtime_lifecycle::RuntimeBackendSnapshot {
                        materialization_status: vibex_core::RuntimeMaterializationStatus::Available,
                        attachment: Some(self.attachment()),
                    })
                } else {
                    Ok(crate::runtime_lifecycle::RuntimeBackendSnapshot {
                        materialization_status:
                            vibex_core::RuntimeMaterializationStatus::NotMaterialized,
                        attachment: None,
                    })
                }
            }

            fn process_snapshot(
                &self,
                _process_id: &vibex_core::RuntimeProcessId,
            ) -> VibexResult<vibex_core::RuntimeProcessSnapshot> {
                Err(VibexError::process(
                    "runtime_process_snapshot_missing",
                    "test process snapshot missing",
                ))
            }

            async fn materialize_owner(
                &self,
                session_id: &VibexSessionId,
            ) -> VibexResult<crate::runtime_lifecycle::RuntimeBackendSnapshot> {
                self.materialized_once.store(true, Ordering::SeqCst);
                let mut states = self.runtime.states.lock().unwrap();
                let state = states.get_mut(session_id).unwrap();
                state.desired = self.settled_selection.clone();
                state.effective = self.settled_selection.clone();
                state.status = SessionRuntimeSelectionStatus::Ready;
                state.pending_switch_id = None;
                state.activation_generation = 2;
                Ok(crate::runtime_lifecycle::RuntimeBackendSnapshot {
                    materialization_status: vibex_core::RuntimeMaterializationStatus::Available,
                    attachment: Some(self.attachment()),
                })
            }

            async fn sweep(
                &self,
                _now_ms: i64,
                _protected_targets: &[crate::runtime_lifecycle::RuntimeLeaseTarget],
            ) -> VibexResult<crate::runtime_lifecycle::RuntimeSweepReport> {
                Ok(crate::runtime_lifecycle::RuntimeSweepReport::default())
            }
        }

        let db_path = temp_db_path("materialize-settles-optional-control");
        let mut initial = selection("gemini-4-neon");
        initial.mode_id = Some("legacy-mode".to_string());
        let settled = selection("gemini-4-neon");
        let session_id = seed_session(&db_path, "materialize-settle", initial.clone());
        let (coordinator, runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);
        let backend = Arc::new(SettlingLifecycleBackend {
            runtime: runtime.clone(),
            settled_selection: settled.clone(),
            materialized_once: AtomicBool::new(false),
            process_id: vibex_core::RuntimeProcessId::new(),
            binding_id: RuntimeBindingId::new(),
        });
        let lifecycle = Arc::new(
            crate::runtime_lifecycle::RuntimeLifecycleService::new(
                backend,
                crate::runtime_lifecycle::RuntimeLifecycleConfig::default(),
            )
            .unwrap(),
        );
        lifecycle.start(&tokio::runtime::Handle::current()).unwrap();
        coordinator
            .install_runtime_lifecycle(lifecycle.clone())
            .unwrap();

        let submission_id = coordinator
            .prepare_submission(request(&session_id, "settle-after-materialize", initial))
            .unwrap();
        let items = coordinator
            .wait_for_submission(&submission_id)
            .await
            .expect(
                "submission must normalize and dispatch after materialization settles optional mode",
            );
        assert!(!items.is_empty());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
        let state = coordinator.get_submission_by_id(&submission_id).unwrap();
        assert_eq!(state.status, MessageSubmissionStatus::Completed);
        assert_eq!(state.desired_runtime, settled);
        lifecycle.stop().await.unwrap();
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn watched_session_guard_cleans_up_on_task_abort_and_allows_next_worker() {
        let db_path = temp_db_path("watched-guard-abort");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "watched-guard-abort", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), true);

        let first_id = coordinator
            .prepare_submission(request(&session_id, "abort-first", initial.clone()))
            .unwrap();
        coordinator
            .watched_sessions
            .lock()
            .unwrap()
            .insert(session_id.clone());
        let guard = WatchedSessionGuard::new(coordinator.clone(), session_id.clone());
        let drain_coordinator = coordinator.clone();
        let drain_session_id = session_id.clone();
        let handle = tokio::spawn(async move {
            drain_coordinator
                .drain_session(drain_session_id, guard)
                .await;
        });

        tokio::time::timeout(Duration::from_secs(2), dispatcher.started.notified())
            .await
            .expect("worker should reach dispatcher before abort");
        assert!(
            coordinator
                .watched_sessions
                .lock()
                .unwrap()
                .contains(&session_id)
        );

        handle.abort();
        let join_err = handle
            .await
            .expect_err("aborted task should return JoinError");
        assert!(join_err.is_cancelled());
        assert!(
            !coordinator
                .watched_sessions
                .lock()
                .unwrap()
                .contains(&session_id),
            "aborting drain_session must remove session_id from watched_sessions"
        );

        // Subsequent submission for the same session must spawn a fresh worker and drain.
        let second_id = coordinator
            .prepare_submission(request(&session_id, "abort-second", initial))
            .unwrap();
        let items = coordinator
            .wait_for_submission(&second_id)
            .await
            .expect("next worker should drain after aborted worker cleanup");
        assert!(!items.is_empty());
        assert_eq!(
            coordinator.get_submission_by_id(&first_id).unwrap().status,
            MessageSubmissionStatus::AmbiguousPromptDispatch
        );
        assert_eq!(
            coordinator.get_submission_by_id(&second_id).unwrap().status,
            MessageSubmissionStatus::Completed
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn watched_session_guard_cleans_up_on_worker_panic_and_allows_next_worker() {
        struct PanicOnceDispatcher {
            db_path: PathBuf,
            panic_next: AtomicBool,
            calls: AtomicUsize,
        }

        #[async_trait]
        impl MessageDispatchExecutor for PanicOnceDispatcher {
            async fn dispatch_message(
                &self,
                _submission_id: MessageSubmissionId,
                request: SendAgentMessageRequest,
            ) -> VibexResult<Vec<TimelineItem>> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if self.panic_next.swap(false, Ordering::SeqCst) {
                    panic!("simulated dispatcher panic");
                }
                let mut conn = open_database(&self.db_path)?;
                let user = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: request.text,
                        attachments: request.attachments,
                        ..Default::default()
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                let reply = TimelineRepository::append(
                    &mut conn,
                    &request.session_id,
                    TimelineSource::Agent,
                    TimelinePayload::AgentMessage(AgentMessagePayload {
                        text: "recovered".to_string(),
                        is_final: true,
                    }),
                    request.correlation_id.as_ref(),
                    None,
                    TimelineRedactionState::None,
                )?;
                Ok(vec![user, reply])
            }
        }

        let db_path = temp_db_path("watched-guard-panic");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "watched-guard-panic", initial.clone());
        let runtime = Arc::new(MockRuntimeSelection {
            db_path: db_path.clone(),
            states: Mutex::new(HashMap::from([(
                session_id.clone(),
                AgentSessionRuntimeSelectionState {
                    desired: initial.clone(),
                    effective: initial.clone(),
                    status: SessionRuntimeSelectionStatus::Ready,
                    session_revision: 0,
                    selection_revision: 0,
                    current_binding_id: None,
                    activation_generation: 0,
                    pending_switch_id: None,
                    actionable_error: None,
                },
            )])),
            scripted_reads: Mutex::new(HashMap::new()),
            set_calls: AtomicUsize::new(0),
            fresh_calls: AtomicUsize::new(0),
            normalized_desired: Mutex::new(None),
            set_desired_error: Mutex::new(None),
            keep_failed_on_set: AtomicBool::new(false),
        });
        let dispatcher = Arc::new(PanicOnceDispatcher {
            db_path: db_path.clone(),
            panic_next: AtomicBool::new(true),
            calls: AtomicUsize::new(0),
        });
        let dispatcher_trait: Arc<dyn MessageDispatchExecutor> = dispatcher.clone();
        let coordinator = Arc::new(
            MessageSubmissionCoordinator::new(
                &db_path,
                runtime,
                Arc::downgrade(&dispatcher_trait),
                MessageSubmissionCoordinatorConfig {
                    poll_interval: Duration::from_millis(2),
                    fallback_poll_interval: Duration::from_millis(2),
                },
            )
            .unwrap(),
        );

        let panicked_id = coordinator
            .prepare_submission(request(&session_id, "panic-first", initial.clone()))
            .unwrap();
        coordinator
            .start_session_worker(session_id.clone())
            .unwrap();

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let called = dispatcher.calls.load(Ordering::SeqCst) >= 1;
            let watched = coordinator
                .watched_sessions
                .lock()
                .unwrap()
                .contains(&session_id);
            if called && !watched {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "panicked worker should have released watched_sessions"
            );
            sleep(Duration::from_millis(5)).await;
        }

        let next_id = coordinator
            .prepare_submission(request(&session_id, "panic-second", initial))
            .unwrap();
        let items = coordinator
            .wait_for_submission(&next_id)
            .await
            .expect("new worker must start and complete after prior worker panicked");
        assert!(!items.is_empty());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            coordinator
                .get_submission_by_id(&panicked_id)
                .unwrap()
                .status,
            MessageSubmissionStatus::AmbiguousPromptDispatch
        );
        assert_eq!(
            coordinator.get_submission_by_id(&next_id).unwrap().status,
            MessageSubmissionStatus::Completed
        );
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn watched_session_guard_finish_preserves_respawned_worker_and_resubmission_drains() {
        let db_path = temp_db_path("watched-guard-resubmit");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "watched-guard-resubmit", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);

        // Verify the disarmable race invariant directly: calling `finish()` releases the
        // old registration, and if a concurrent recheck re-inserts `session_id` before
        // `guard` drops on return, dropping `guard` must NOT remove the new entry.
        {
            coordinator
                .watched_sessions
                .lock()
                .unwrap()
                .insert(session_id.clone());
            let mut guard = WatchedSessionGuard::new(coordinator.clone(), session_id.clone());
            guard.finish();
            assert!(
                !coordinator
                    .watched_sessions
                    .lock()
                    .unwrap()
                    .contains(&session_id)
            );
            coordinator
                .watched_sessions
                .lock()
                .unwrap()
                .insert(session_id.clone());
            drop(guard);
            assert!(
                coordinator
                    .watched_sessions
                    .lock()
                    .unwrap()
                    .contains(&session_id),
                "dropping a finished guard must never clobber a re-spawned worker entry"
            );
            coordinator
                .watched_sessions
                .lock()
                .unwrap()
                .remove(&session_id);
        }

        // End-to-end: normal drain exit followed immediately by another submission drains cleanly.
        let first_items = coordinator
            .submit(request(&session_id, "resubmit-1", initial.clone()))
            .await
            .expect("first submission should complete");
        assert!(!first_items.is_empty());

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while coordinator
            .watched_sessions
            .lock()
            .unwrap()
            .contains(&session_id)
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "watched_sessions should release after normal drain exit"
            );
            sleep(Duration::from_millis(2)).await;
        }

        let second_items = coordinator
            .submit(request(&session_id, "resubmit-2", initial))
            .await
            .expect("immediate re-submission after drain exit should complete");
        assert!(!second_items.is_empty());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);
        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn poisoned_coordinator_mutexes_recover_cleanly() {
        let db_path = temp_db_path("poisoned-mutexes");
        let initial = selection("gpt-5");
        let session_id = seed_session(&db_path, "poisoned-mutexes", initial.clone());
        let (coordinator, _runtime, dispatcher) =
            harness(&db_path, &session_id, initial.clone(), false);

        // Poison every std::sync::Mutex field owned by MessageSubmissionCoordinator.
        let poison_target = coordinator.clone();
        let _ = std::thread::spawn(move || {
            let _g1 = poison_target.watched_sessions.lock().unwrap();
            let _g2 = poison_target.dispatch_gates.lock().unwrap();
            let _g3 = poison_target.runtime_lifecycle.lock().unwrap();
            let _g4 = poison_target.dispatched_prompts.lock().unwrap();
            let _g5 = poison_target.announced_pending_submissions.lock().unwrap();
            panic!("intentional poison");
        })
        .join();

        assert!(coordinator.watched_sessions.is_poisoned());
        assert!(coordinator.dispatch_gates.is_poisoned());
        assert!(coordinator.runtime_lifecycle.is_poisoned());
        assert!(coordinator.dispatched_prompts.is_poisoned());
        assert!(coordinator.announced_pending_submissions.is_poisoned());

        // Exercise pause_session_dispatch, list_pending_submissions, notify_prompt_persisted,
        // start_session_worker, drain_session, dispatch, and finish_session_worker.
        let pause_guard = coordinator
            .pause_session_dispatch(&session_id)
            .await
            .expect("poisoned dispatch_gates mutex must recover");
        drop(pause_guard);

        let submission_id = coordinator
            .prepare_submission(request(&session_id, "after-poison", initial))
            .expect("poisoned announced_pending_submissions mutex must recover");
        let pending = coordinator
            .list_pending_submissions()
            .expect("list_pending_submissions must recover poisoned mutex");
        assert_eq!(pending.len(), 1);
        coordinator.notify_prompt_persisted(&submission_id, Vec::new());

        let items = coordinator
            .wait_for_submission(&submission_id)
            .await
            .expect("submission must drain cleanly even with poisoned coordinator mutexes");
        assert!(!items.is_empty());
        assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while coordinator
            .watched_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&session_id)
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "finish_session_worker must recover poisoned watched_sessions mutex"
            );
            sleep(Duration::from_millis(2)).await;
        }
        cleanup_db(db_path);
    }
}
