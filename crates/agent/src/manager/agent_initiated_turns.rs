//! Turns an Agent starts on its own, with no prompt open.
//!
//! Claude Code starts a model turn when a command it sent to the background
//! finishes, and reports on it without the user sending anything. A provider
//! reports such a turn on the session-scoped sink, bracketed by
//! [`ProviderSessionEvent::AgentTurnStarted`] and
//! [`ProviderSessionEvent::AgentTurnEnded`]. The pump below records it the way
//! a prompt turn is recorded: the session is `running` while it streams, its
//! rows coalesce and compact like a prompt turn's, every client hears about
//! it through the same live channels, and the session settles when it ends.
//!
//! The timeline marks where the turn begins with a system notice, so the
//! reader can tell that no prompt asked for what follows; nothing is recorded
//! as a user message.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::{broadcast, mpsc};
use vibex_core::{
    AGENT_INITIATED_TURN_CORRELATION_PREFIX, AgentNotificationIntent, AgentSession,
    AgentSessionState, SystemNoticeLevel, SystemNoticePayload, TimelineItem, TimelineLiveEvent,
    TimelinePayload, TimelineRedactionState, TimelineSource, VibexResult, VibexSessionId,
};
use vibex_db::{
    DbConnection, ElicitationRepository, PermissionRepository, SessionRepository,
    SessionTerminalRepository, TimelineRepository, open_database,
};

use super::{attention_notification, should_coalesce_provider_event};
use crate::adapter::{ProviderEvent, ProviderSessionEvent};

/// The notice that opens a turn the Agent started on its own.
pub(crate) const AGENT_INITIATED_TURN_NOTICE: &str = "The agent continued on its own after its turn ended, without a new message (for example, because a background task finished).";

/// A turn the Agent started on its own, while it is open.
#[derive(Debug, Clone)]
pub(super) struct AgentInitiatedTurn {
    turn_id: String,
    /// The sequence of the notice that opens the turn. The turn's streamed
    /// rows coalesce after it, and compaction starts at it.
    first_sequence: i64,
    /// The newest row the turn recorded.
    last_item: Option<TimelineItem>,
}

/// Open Agent-initiated turns by session id, shared by the manager and the
/// pumps.
pub(super) type AgentInitiatedTurns = Arc<StdMutex<HashMap<String, AgentInitiatedTurn>>>;

/// Ends the Agent's own turn on `session_id` before a prompt claims the
/// session, compacts any streamed rows it wrote, and returns whether one was
/// open.
///
/// The provider ends its side when the prompt reaches it; whatever the Agent
/// still streams then belongs to the prompt. The tracking entry and the state
/// change happen under one lock so the pump cannot settle the session from
/// under the prompt that is about to claim it.
pub(super) fn yield_agent_initiated_turn(
    turns: &AgentInitiatedTurns,
    conn: &mut DbConnection,
    session_id: &VibexSessionId,
) -> VibexResult<bool> {
    let mut turns = turns
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(turn) = turns.remove(session_id.as_str()) else {
        return Ok(false);
    };
    SessionRepository::transition_state(
        conn,
        session_id,
        AgentSessionState::Running,
        AgentSessionState::Idle,
    )?;
    drop(turns);
    if let Ok(last_sequence) = TimelineRepository::timeline_end_sequence(conn, session_id) {
        let _ = TimelineRepository::compact_streamed_segments(
            conn,
            session_id,
            turn.first_sequence - 1,
            last_sequence,
        );
    }
    Ok(true)
}

/// Forgets the Agent's own turn on `session_id` without touching the session
/// state, for a caller that settles the state itself (an interrupt).
pub(super) fn forget_agent_initiated_turn(
    turns: &AgentInitiatedTurns,
    session_id: &VibexSessionId,
) {
    turns
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(session_id.as_str());
}

pub(super) fn agent_initiated_turn_open(
    turns: &AgentInitiatedTurns,
    session_id: &VibexSessionId,
) -> bool {
    turns
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(session_id.as_str())
}

/// Whether `payload` is the end of a row in an Agent's background task list.
fn ends_background_task(payload: &TimelinePayload) -> bool {
    matches!(
        payload,
        TimelinePayload::Collaboration(collaboration)
            if collaboration.action == vibex_core::BACKGROUND_TASK_COLLABORATION_ACTION
                && matches!(
                    collaboration.status,
                    vibex_core::ToolCallStatus::Completed | vibex_core::ToolCallStatus::Failed
                )
    )
}

/// One session's out-of-turn event pump.
pub(super) struct SessionEventPump {
    pub(super) db_path: PathBuf,
    pub(super) session_id: VibexSessionId,
    pub(super) live_events: broadcast::Sender<TimelineLiveEvent>,
    pub(super) session_events: broadcast::Sender<AgentSession>,
    pub(super) notification_events: broadcast::Sender<AgentNotificationIntent>,
    pub(super) agent_turns: AgentInitiatedTurns,
    /// Sessions with a prompt turn in flight (the manager's live set).
    pub(super) prompt_turns: Arc<StdMutex<HashSet<String>>>,
}

impl SessionEventPump {
    /// Records every event until the provider drops its last sender, then
    /// settles a turn that was still open.
    pub(super) async fn run(self, mut receiver: mpsc::UnboundedReceiver<ProviderSessionEvent>) {
        let mut conn: Option<DbConnection> = None;
        while let Some(event) = receiver.recv().await {
            let Some(connection) = self.connection(&mut conn) else {
                continue;
            };
            let outcome = match event {
                ProviderSessionEvent::AgentTurnStarted { turn_id } => {
                    self.begin_turn(connection, turn_id)
                }
                ProviderSessionEvent::AgentTurnEnded { turn_id } => {
                    self.end_turn(connection, Some(&turn_id))
                }
                ProviderSessionEvent::Event(event) => self.record(connection, event),
            };
            if let Err(error) = outcome {
                tracing::warn!(
                    target: "vibex_agent",
                    session_id = %self.session_id,
                    error_code = %error.code,
                    "an out-of-turn provider event could not be recorded"
                );
                // The next event reopens the connection.
                conn = None;
            }
        }
        // The attachment that streamed the turn is gone, so nothing will end
        // it: settle it here rather than leave the session running.
        if let Some(connection) = self.connection(&mut conn) {
            let _ = self.end_turn(connection, None);
        }
    }

    fn connection<'a>(&self, conn: &'a mut Option<DbConnection>) -> Option<&'a mut DbConnection> {
        if conn.is_none() {
            *conn = open_database(&self.db_path).ok();
        }
        conn.as_mut()
    }

    fn prompt_turn_in_flight(&self) -> bool {
        self.prompt_turns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(self.session_id.as_str())
    }

    fn begin_turn(&self, conn: &mut DbConnection, turn_id: String) -> VibexResult<()> {
        // A prompt owns the session; its own turn records what streams.
        if self.prompt_turn_in_flight() {
            return Ok(());
        }
        let mut turns = self
            .agent_turns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(open) = turns.get_mut(self.session_id.as_str()) {
            // The provider ends a turn before it starts the next one, so this
            // only renames the open turn after a lost end.
            open.turn_id = turn_id;
            return Ok(());
        }
        let Some(session) = SessionRepository::get(conn, &self.session_id)? else {
            return Ok(());
        };
        // Only a settled session can be claimed. Anything else (a prompt that
        // is being admitted, a card that waits on the user, a closed session)
        // keeps its state, and the events are recorded as they come.
        if !matches!(
            session.state,
            AgentSessionState::Idle | AgentSessionState::Error
        ) || !SessionRepository::transition_state(
            conn,
            &self.session_id,
            session.state,
            AgentSessionState::Running,
        )? {
            return Ok(());
        }
        let notice_correlation_id = format!("{AGENT_INITIATED_TURN_CORRELATION_PREFIX}{turn_id}");
        let notice = TimelineRepository::append_with_attribution(
            conn,
            &self.session_id,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: AGENT_INITIATED_TURN_NOTICE.to_string(),
            }),
            None,
            Some(notice_correlation_id.as_str()),
            TimelineRedactionState::None,
            None,
        )?;
        turns.insert(
            self.session_id.as_str().to_string(),
            AgentInitiatedTurn {
                turn_id,
                first_sequence: notice.sequence,
                last_item: Some(notice.clone()),
            },
        );
        drop(turns);
        self.publish_item(notice);
        self.publish_session(conn);
        Ok(())
    }

    fn record(&self, conn: &mut DbConnection, event: ProviderEvent) -> VibexResult<()> {
        // Session metadata is applied by a prompt turn's policy; out of turn
        // there is no prompt to check a provider title against.
        if event.session_title.is_some() {
            return Ok(());
        }
        let first_sequence = self
            .agent_turns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(self.session_id.as_str())
            .map(|turn| turn.first_sequence);
        let Some(first_sequence) = first_sequence else {
            // Once a prompt turn has taken the session over, late turn output
            // from the yielded agent turn must not append after the new user
            // message; only out-of-turn session state (goals, notices, the end
            // of a background task) applies. A detach or crash in the middle
            // of a prompt ends the task list's rows here, and dropping them
            // would leave those tasks listed as running for good.
            if self.prompt_turn_in_flight()
                && !matches!(
                    event.payload,
                    TimelinePayload::Goal(_) | TimelinePayload::SystemNotice(_)
                )
                && !ends_background_task(&event.payload)
            {
                return Ok(());
            }
            // Session state outside any turn, such as a goal-loop transition.
            let item = TimelineRepository::append_with_attribution(
                conn,
                &self.session_id,
                event.source,
                event.payload,
                None,
                event.provider_correlation_id.as_deref(),
                event.redaction_state,
                None,
            )?;
            self.publish_item(item);
            self.publish_session(conn);
            return Ok(());
        };

        let mut waits_on_user = false;
        if let TimelinePayload::PermissionRequest(permission) = &event.payload {
            PermissionRepository::insert_request(conn, permission)?;
            waits_on_user = true;
        }
        if let TimelinePayload::ElicitationRequest(elicitation) = &event.payload {
            ElicitationRepository::insert_request(conn, elicitation)?;
            waits_on_user = true;
        }
        let item = if should_coalesce_provider_event(&event)
            && let Some(provider_correlation_id) = event.provider_correlation_id.as_deref()
        {
            TimelineRepository::upsert_by_provider_correlation(
                conn,
                &self.session_id,
                event.source,
                event.payload,
                provider_correlation_id,
                first_sequence,
                event.redaction_state,
                None,
            )?
        } else {
            TimelineRepository::append_with_attribution(
                conn,
                &self.session_id,
                event.source,
                event.payload,
                None,
                event.provider_correlation_id.as_deref(),
                event.redaction_state,
                None,
            )?
        };
        {
            let mut turns = self
                .agent_turns
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(turn) = turns.get_mut(self.session_id.as_str()) {
                turn.last_item = Some(item.clone());
            }
        }
        self.publish_item(item.clone());
        if waits_on_user {
            if SessionRepository::transition_state(
                conn,
                &self.session_id,
                AgentSessionState::Running,
                AgentSessionState::NeedsInput,
            )? {
                self.publish_session(conn);
            }
            if let Some(notification) = attention_notification(&item) {
                let _ = self.notification_events.send(notification);
            }
        }
        Ok(())
    }

    /// Settles the open turn (`turn_id`, when given) and returns the session
    /// to `idle`, or to `needs_input` while a card it raised is unanswered.
    fn end_turn(&self, conn: &mut DbConnection, turn_id: Option<&str>) -> VibexResult<()> {
        let mut turns = self
            .agent_turns
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(open) = turns.get(self.session_id.as_str()) else {
            return Ok(());
        };
        if turn_id.is_some_and(|turn_id| turn_id != open.turn_id) {
            return Ok(());
        }
        let Some(turn) = turns.remove(self.session_id.as_str()) else {
            return Ok(());
        };
        let waiting_on_user = !PermissionRepository::pending_for_session(conn, &self.session_id)?
            .is_empty()
            || !ElicitationRepository::pending_for_session(conn, &self.session_id)?.is_empty();
        let settled_idle = if waiting_on_user {
            SessionRepository::transition_state(
                conn,
                &self.session_id,
                AgentSessionState::Running,
                AgentSessionState::NeedsInput,
            )?;
            false
        } else {
            SessionRepository::transition_state(
                conn,
                &self.session_id,
                AgentSessionState::Running,
                AgentSessionState::Idle,
            )? || SessionRepository::transition_state(
                conn,
                &self.session_id,
                AgentSessionState::NeedsInput,
                AgentSessionState::Idle,
            )?
        };
        drop(turns);
        self.publish_session(conn);
        // The streamed rows served the live view; fold them the way a prompt
        // turn's are folded. Best effort, as there.
        if let Ok(last_sequence) = TimelineRepository::timeline_end_sequence(conn, &self.session_id)
        {
            let _ = TimelineRepository::compact_streamed_segments(
                conn,
                &self.session_id,
                turn.first_sequence - 1,
                last_sequence,
            );
        }
        if settled_idle
            && let Some(item) = turn.last_item.as_ref()
            && super::should_publish_agent_initiated_turn_completed_notification(
                conn,
                &self.session_id,
                turn.first_sequence - 1,
            )
        {
            let _ = self
                .notification_events
                .send(AgentNotificationIntent::turn_completed(item));
        }
        Ok(())
    }

    fn publish_item(&self, item: TimelineItem) {
        let _ = self.live_events.send(TimelineLiveEvent {
            session_id: item.session_id.clone(),
            sequence: item.sequence,
            item,
        });
    }

    fn publish_session(&self, conn: &DbConnection) {
        // Hydrated: this snapshot replaces the row a client is already
        // drawing. A plain read here stripped a terminal session's link on the
        // first event its Agent produced, which took the terminal off screen
        // one frame after it appeared.
        if let Ok(Some(session)) =
            SessionTerminalRepository::get_with_terminal(conn, &self.session_id)
        {
            let _ = self.session_events.send(session);
        }
    }
}
