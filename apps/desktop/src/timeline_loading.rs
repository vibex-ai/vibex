use std::{cell::RefCell, collections::BTreeMap, path::PathBuf, rc::Rc};

use vibex_core::{
    AgentSessionState, TimelineItem, TimelineLiveEvent, TimelineTurnStart, VibexError, VibexResult,
    VibexSessionId,
};
use vibex_desktop_model::{
    ReasoningDisplayMode, TimelineConversationTurn, TimelineModel, TimelineRow,
};

use super::{
    ConversationTurnsSummary, VibexWorkbench, materialize_timeline_items_images,
    reset_pending_user_requests, timeline_turn_anchor_span,
};

/// Why an otherwise-valid prepared window was not installed.
#[derive(Debug)]
pub(super) enum TimelineInstall {
    Installed,
    /// The read raced a replacement or a non-live edit; re-read.
    Stale,
    /// The window skipped stored rows in the middle of its span; the caller
    /// must re-read contiguously rather than install a conversation with a hole.
    Omitted,
    /// The window opens below the turn the reader's anchor names. Installing
    /// it would throw the reader out of their place; the caller re-reads once
    /// with the anchor covered, and installs the next answer regardless.
    AnchorLost,
}

/// A history snapshot prepared away from the UI thread. The UI only installs
/// the normalized model and retained turn handles once the request is current.
pub(super) struct PreparedTimeline {
    timeline: TimelineModel,
    turns: Vec<TimelineConversationTurn>,
    state: Option<AgentSessionState>,
    pending: bool,
    reasoning: ReasoningDisplayMode,
    /// Whether history exists below the prepared window.
    ///
    /// Carried with the snapshot because only the read that produced it knows:
    /// a resumed load refreshes the tail above a prefix and must not overwrite
    /// what that prefix already knew about the history below it.
    timeline_has_older: bool,
    /// Stored rows the read skipped in the middle of its own span.
    ///
    /// A window assembled from a live turn and the turns above it leaves the
    /// live turn's middle out when its tail cap cuts. The page reports the
    /// range; the view refuses it, because installing it would show a
    /// conversation with a hole that `has_older` cannot fetch back.
    timeline_omitted: Option<vibex_core::TimelineSequenceGap>,
    /// Whether the prepared window's oldest row sits inside a turn.
    ///
    /// Carried for the same reason: a resumed load keeps the prefix's own
    /// leading end, so only the read that produced a window can say whether that
    /// window opens on a turn boundary.
    timeline_starts_mid_turn: bool,
    /// Where the turn the window opens inside begins, when it opens inside one.
    ///
    /// The same rule: a resumed load keeps the prefix's own leading end, so the
    /// anchor either comes with the window that was read or is the one the
    /// prefix was installed with.
    leading_turn_start: Option<TimelineTurnStart>,
}

/// Only the request owns this buffer. Its weak view reference expires on
/// cancellation, so inactive sessions never accumulate an abandoned event log.
pub(super) struct TimelineLoadUpdates {
    revision: u64,
    invalidated: bool,
    items: BTreeMap<i64, TimelineItem>,
    settled_epoch_at_load_start: u64,
}

impl TimelineLoadUpdates {
    pub(super) fn record(&mut self, events: &[TimelineLiveEvent], revision: u64) {
        self.invalidated |= self.revision != revision;
        for event in events {
            let replaced_user_turn = matches!(
                event.item.payload,
                vibex_core::TimelinePayload::UserMessage(_)
            ) && (self
                .items
                .get(&event.sequence)
                .is_some_and(|prev| prev.id != event.item.id)
                || self
                    .items
                    .keys()
                    .next_back()
                    .is_some_and(|&max_seq| max_seq > event.sequence));
            if replaced_user_turn {
                let _ = self.items.split_off(&(event.sequence + 1));
            }
            self.items.insert(event.sequence, event.item.clone());
        }
    }

    pub(super) fn advance(&mut self, revision: u64) {
        self.revision = revision;
    }
}

impl PreparedTimeline {
    fn replay_live_updates(&mut self, updates: &mut TimelineLoadUpdates) {
        let Some(session_id) = self.timeline.session_id.clone() else {
            return;
        };
        let replayed =
            self.timeline
                .apply_live_batch(
                    std::mem::take(&mut updates.items)
                        .into_values()
                        .map(|item| TimelineLiveEvent {
                            session_id: session_id.clone(),
                            sequence: item.sequence,
                            item,
                        }),
                );
        if replayed > 0 {
            // Only a read overlapping a live batch needs a catch-up projection.
            // The common history path arrives completely prepared.
            self.turns = self.timeline.conversation_turns_with_reasoning_mode(
                self.state,
                self.pending,
                self.reasoning,
            );
        }
    }

    /// Prepares a window the caller knows nothing about the history of.
    #[cfg(test)]
    pub(super) async fn prepare(
        session_id: VibexSessionId,
        items: Vec<TimelineItem>,
        state: Option<AgentSessionState>,
        pending: bool,
        reasoning: ReasoningDisplayMode,
    ) -> VibexResult<Self> {
        Self::prepare_with_older(
            session_id, items, false, false, None, None, state, pending, reasoning,
        )
        .await
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn prepare_with_older(
        session_id: VibexSessionId,
        items: Vec<TimelineItem>,
        timeline_has_older: bool,
        timeline_starts_mid_turn: bool,
        leading_turn_start: Option<TimelineTurnStart>,
        timeline_omitted: Option<vibex_core::TimelineSequenceGap>,
        state: Option<AgentSessionState>,
        pending: bool,
        reasoning: ReasoningDisplayMode,
    ) -> VibexResult<Self> {
        Self::prepare_with_older_in(
            session_id,
            items,
            timeline_has_older,
            timeline_starts_mid_turn,
            leading_turn_start,
            timeline_omitted,
            state,
            pending,
            reasoning,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn prepare_with_older_in(
        session_id: VibexSessionId,
        mut items: Vec<TimelineItem>,
        timeline_has_older: bool,
        timeline_starts_mid_turn: bool,
        leading_turn_start: Option<TimelineTurnStart>,
        timeline_omitted: Option<vibex_core::TimelineSequenceGap>,
        state: Option<AgentSessionState>,
        pending: bool,
        reasoning: ReasoningDisplayMode,
        clipboard_bucket: Option<PathBuf>,
    ) -> VibexResult<Self> {
        tokio::task::spawn_blocking(move || {
            if let Some(bucket) = clipboard_bucket.as_deref() {
                materialize_timeline_items_images(&mut items, Some(bucket));
            }
            let mut timeline = TimelineModel::default();
            timeline.replace_authoritative_with_leading_turn_start(
                session_id,
                items,
                leading_turn_start,
            );
            let turns = timeline.conversation_turns_with_reasoning_mode(state, pending, reasoning);
            Self {
                timeline,
                turns,
                state,
                pending,
                reasoning,
                timeline_has_older,
                timeline_omitted,
                timeline_starts_mid_turn,
                leading_turn_start,
            }
        })
        .await
        .map_err(|_| {
            VibexError::storage(
                "timeline_preparation_failed",
                "Could not prepare conversation history",
            )
        })
    }
}

impl VibexWorkbench {
    pub(super) fn begin_timeline_load(&mut self) -> Rc<RefCell<TimelineLoadUpdates>> {
        let updates = Rc::new(RefCell::new(TimelineLoadUpdates {
            revision: self.timeline.revision,
            invalidated: false,
            items: BTreeMap::new(),
            settled_epoch_at_load_start: self.current_optimistic_settle_epoch(),
        }));
        self.timeline_load_updates = Rc::downgrade(&updates);
        updates
    }

    pub(super) fn install_prepared_timeline(
        &mut self,
        prepared: PreparedTimeline,
        updates: &mut TimelineLoadUpdates,
    ) -> TimelineInstall {
        self.install_prepared_timeline_inner(prepared, updates, false)
    }

    /// The install a covering re-read lands through: the reader's place has
    /// already been given its one recovery read, so the answer is installed
    /// even when it still cannot reach the anchored turn.
    pub(super) fn install_prepared_timeline_covering(
        &mut self,
        prepared: PreparedTimeline,
        updates: &mut TimelineLoadUpdates,
    ) -> TimelineInstall {
        self.install_prepared_timeline_inner(prepared, updates, true)
    }

    fn install_prepared_timeline_inner(
        &mut self,
        mut prepared: PreparedTimeline,
        updates: &mut TimelineLoadUpdates,
        anchor_recovery_spent: bool,
    ) -> TimelineInstall {
        // Edits/replacements outside the live stream invalidate the read. Live
        // events, including same-sequence revisions, are replayed over it.
        if updates.invalidated || self.timeline.revision != updates.revision {
            return TimelineInstall::Stale;
        }
        // A window that skipped stored rows is not a projection of the
        // conversation, whatever its own end probes say: the hole is in the
        // middle of the span, so `has_older` is false while rows are missing
        // and no later read would ask for them. Refusing the install sends the
        // caller through its authoritative reload, which reads a contiguous
        // window.
        if prepared.timeline_omitted.is_some_and(|gap| !gap.is_empty()) {
            return TimelineInstall::Omitted;
        }
        let Some(session_id) = prepared.timeline.session_id.clone() else {
            return TimelineInstall::Stale;
        };
        // A replacement that opens below the turn the reader is holding would
        // throw them out of their place: the anchor resolves to nothing, the
        // old offset describes a taller window, and the list clamps it to the
        // newest row. The read already walks back toward the anchor best
        // effort; when that walk came up short (a failed page under load, the
        // recovery budget), refuse this one answer and ask again with the
        // anchor covered. One refusal only — the covering re-read installs
        // whatever it answers, so a place that cannot be kept costs a single
        // extra read, never a loop.
        if !anchor_recovery_spent
            && !self.timeline_follow.following_bottom
            && self.timeline_follow.has_anchor()
            && prepared.timeline_has_older
            && self.timeline.session_id.as_ref() == Some(&session_id)
            && !prepared.timeline.items.is_empty()
            && self.prepared_window_loses_reader_anchor(&prepared)
        {
            return TimelineInstall::AnchorLost;
        }
        let pre_replay_end = prepared.timeline.authoritative_end_sequence;
        prepared.replay_live_updates(updates);
        self.capture_timeline_scroll_anchor();
        reset_pending_user_requests(
            &mut self.pending_user_request_ids,
            &session_id,
            &prepared.timeline.items,
        );
        self.timeline_starts_mid_turn = prepared.timeline_starts_mid_turn;
        let changed = self.timeline.session_id != prepared.timeline.session_id
            || self.timeline.items != prepared.timeline.items;
        if changed {
            let (turns, changed_turns) =
                reconcile_prepared_turns(&self.conversation_turns_cache, prepared.turns);
            let previous = self.conversation_turns_cache.clone();
            self.invalidate_changed_timeline_content(&previous, &turns);
            for id in changed_turns {
                self.remeasure_timeline_turn(&id);
                self.timeline_estimated_turn_heights.remove(&id);
            }
            prepared.timeline.revision = self.timeline.revision.wrapping_add(1);
            self.timeline = prepared.timeline;
            self.reconcile_pending_user_message_edit();
            self.timeline_item_index.get_mut().invalidate();
            self.invalidate_agent_generation_output_estimate();
            self.invalidate_agent_generation_compaction_count();
            self.conversation_turns_summary = ConversationTurnsSummary::from_turns_after_leading(
                &turns,
                self.timeline_starts_mid_turn,
            );
            self.conversation_turns_cache = Rc::new(turns);
            let key = self.current_conversation_turns_cache_key();
            self.conversation_turns_cache_key = (key.session_state == prepared.state
                && key.agent_turn_pending == prepared.pending
                && key.reasoning_display_mode == prepared.reasoning
                && key.pending_edit.is_none()
                && key.optimistic_messages.is_empty())
            .then_some(key);
            self.timeline_turn_layout_signature_cache.clear();
            self.sync_conversation_turns_render_cache();
        } else {
            self.timeline.needs_authoritative_refetch =
                prepared.timeline.needs_authoritative_refetch;
            // The rows did not move, so the same leading end is described by
            // whichever read last looked at it.
            self.timeline.leading_turn_start = prepared.leading_turn_start;
            self.reconcile_pending_user_message_edit();
        }
        self.timeline_has_older = prepared.timeline_has_older;
        self.timeline_live_gap_sequence = if self.timeline.needs_authoritative_refetch {
            Some(pre_replay_end.unwrap_or(0))
        } else {
            None
        };
        self.reconcile_optimistic_user_message_after_load(updates.settled_epoch_at_load_start);
        TimelineInstall::Installed
    }

    /// Whether installing this window would drop the turn the reader's anchor
    /// names. The anchor's sequence range is the identity that survives a
    /// window change — turn ids are renamed when a page lands above them — so
    /// the range, not the id, is what the prepared turns are asked about.
    fn prepared_window_loses_reader_anchor(&self, prepared: &PreparedTimeline) -> bool {
        let Some(span) = self.timeline_follow.anchor_span else {
            return false;
        };
        if let Some(turn_id) = self.timeline_follow.anchor_row_id.as_deref()
            && prepared.turns.iter().any(|turn| turn.id == turn_id)
        {
            return false;
        }
        !prepared.turns.iter().any(|turn| {
            timeline_turn_anchor_span(turn).is_some_and(|turn_span| {
                span.overlap(turn_span.first_sequence, turn_span.last_sequence) > 0
            })
        })
    }

    /// A same-sequence tool update can replace its output without changing a
    /// projection cache key. Evict only changed row projections; retained text
    /// entities apply the new source incrementally on their next render. Keep
    /// measured geometry until that render instead of replacing it with estimates.
    pub(super) fn invalidate_changed_timeline_content(
        &mut self,
        previous: &[Rc<TimelineConversationTurn>],
        incoming: &[Rc<TimelineConversationTurn>],
    ) {
        let incoming_rows = timeline_rows_by_id(incoming);
        for (id, row) in timeline_rows_by_id(previous) {
            let new = incoming_rows.get(id);
            if new.is_some_and(|new| *new == row) {
                continue;
            }
            self.timeline_markdown_sources.remove(id);
            self.timeline_reasoning_summaries.remove(id);
            self.timeline_tool_card_projections.remove(id);
            self.timeline_file_diff_previews.remove(id);
            if new.is_none() {
                self.timeline_process_unit_heights.remove(id);
            } else if let Some(height) = self.timeline_process_unit_heights.get_mut(id) {
                height.layout_invalidated = true;
            }
        }
        let incoming: BTreeMap<_, _> = incoming
            .iter()
            .map(|turn| (turn.id.as_str(), turn))
            .collect();
        for turn in previous {
            if incoming
                .get(turn.id.as_str())
                .is_none_or(|new| new.as_ref() != turn.as_ref())
            {
                self.timeline_turn_file_changes.remove(&turn.id);
                self.timeline_markdown_sources
                    .remove(&format!("reasoning-live:{}", turn.id));
                if incoming.contains_key(turn.id.as_str()) {
                    self.remeasure_timeline_turn(&turn.id);
                } else {
                    self.invalidate_timeline_turn_measurement(&turn.id);
                }
                self.timeline_estimated_turn_heights.remove(&turn.id);
            }
        }
    }
}

fn timeline_rows_by_id(turns: &[Rc<TimelineConversationTurn>]) -> BTreeMap<&str, &TimelineRow> {
    turns
        .iter()
        .flat_map(|turn| {
            turn.user_row
                .iter()
                .chain(&turn.process_rows)
                .chain(turn.conclusion_row.iter())
        })
        .map(|row| (row.id.as_str(), row))
        .collect()
}

fn reconcile_prepared_turns(
    previous: &[Rc<TimelineConversationTurn>],
    incoming: Vec<TimelineConversationTurn>,
) -> (Vec<Rc<TimelineConversationTurn>>, Vec<String>) {
    let previous: BTreeMap<_, _> = previous
        .iter()
        .map(|turn| (turn.id.as_str(), turn))
        .collect();
    let mut changed = Vec::new();
    let turns = incoming
        .into_iter()
        .map(|turn| {
            if let Some(old) = previous
                .get(turn.id.as_str())
                .filter(|old| old.as_ref() == &turn)
            {
                Rc::clone(old)
            } else {
                changed.push(turn.id.clone());
                Rc::new(turn)
            }
        })
        .collect();
    (turns, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AgentMessagePayload, TimelineItemId, TimelinePayload, TimelineRedactionState,
        TimelineSource, UserMessagePayload,
    };

    fn item(session: &VibexSessionId, sequence: i64, user: bool, text: &str) -> TimelineItem {
        let payload = if user {
            TimelinePayload::UserMessage(UserMessagePayload {
                text: text.into(),
                ..Default::default()
            })
        } else {
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: text.into(),
                is_final: true,
            })
        };
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: session.clone(),
            sequence,
            timestamp_ms: sequence,
            source: if user {
                TimelineSource::User
            } else {
                TimelineSource::Agent
            },
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        }
    }

    #[tokio::test]
    async fn history_reuses_unchanged_turn_handles_after_a_later_answer_changes() {
        let session = VibexSessionId::new();
        let mut items = vec![
            item(&session, 1, true, "first"),
            item(&session, 2, false, "answer one"),
            item(&session, 3, true, "second"),
            item(&session, 4, false, "answer two"),
        ];
        let initial = PreparedTimeline::prepare(
            session.clone(),
            items.clone(),
            None,
            false,
            ReasoningDisplayMode::LatestAtBottom,
        )
        .await
        .unwrap();
        let previous: Vec<_> = initial.turns.into_iter().map(Rc::new).collect();
        assert_eq!(previous.len(), 2);
        items[3].payload = TimelinePayload::AgentMessage(AgentMessagePayload {
            text: "corrected answer".into(),
            is_final: true,
        });
        let incoming = PreparedTimeline::prepare(
            session,
            items,
            None,
            false,
            ReasoningDisplayMode::LatestAtBottom,
        )
        .await
        .unwrap();
        let (turns, changed) = reconcile_prepared_turns(&previous, incoming.turns);
        assert!(Rc::ptr_eq(&previous[0], &turns[0]));
        assert!(!Rc::ptr_eq(&previous[1], &turns[1]));
        assert_eq!(changed, vec![turns[1].id.clone()]);
    }

    #[tokio::test]
    async fn history_replays_appends_and_same_sequence_live_revisions() {
        let session = VibexSessionId::new();
        let first = item(&session, 1, true, "question");
        let mut answer = item(&session, 2, false, "old answer");
        let mut prepared = PreparedTimeline::prepare(
            session.clone(),
            vec![first, answer.clone()],
            None,
            false,
            ReasoningDisplayMode::LatestAtBottom,
        )
        .await
        .unwrap();
        answer.payload = TimelinePayload::AgentMessage(AgentMessagePayload {
            text: "live answer".into(),
            is_final: true,
        });
        let appended = item(&session, 3, true, "next question");
        let mut updates = TimelineLoadUpdates {
            revision: 1,
            invalidated: false,
            items: BTreeMap::new(),
            settled_epoch_at_load_start: 0,
        };
        updates.record(
            &[answer.clone(), appended.clone()]
                .into_iter()
                .map(|item| TimelineLiveEvent {
                    session_id: session.clone(),
                    sequence: item.sequence,
                    item,
                })
                .collect::<Vec<_>>(),
            1,
        );
        updates.advance(2);
        prepared.replay_live_updates(&mut updates);
        assert_eq!(prepared.timeline.items.len(), 3);
        assert_eq!(prepared.timeline.items[1], answer);
        assert_eq!(prepared.timeline.items[2], appended);
        assert!(!prepared.timeline.needs_authoritative_refetch);
        assert!(updates.items.is_empty());
    }

    #[test]
    fn non_live_replacements_invalidate_a_history_read_and_cancellation_releases_its_buffer() {
        let updates = Rc::new(RefCell::new(TimelineLoadUpdates {
            revision: 1,
            invalidated: false,
            items: BTreeMap::new(),
            settled_epoch_at_load_start: 0,
        }));
        let weak = Rc::downgrade(&updates);
        updates.borrow_mut().record(&[], 2);
        updates.borrow_mut().advance(3);
        assert!(updates.borrow().invalidated);
        drop(updates);
        assert!(weak.upgrade().is_none());
    }

    #[tokio::test]
    async fn prepare_with_older_in_materializes_local_data_image_attachments_with_fallback() {
        use base64::Engine as _;

        let session = VibexSessionId::new();
        let mut jpeg_bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            2,
            image::Rgb([200, 40, 20]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg_bytes),
            image::ImageFormat::Jpeg,
        )
        .expect("encode test jpeg");
        let data_uri = format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes)
        );
        let make_items = || {
            vec![TimelineItem {
                id: TimelineItemId::new(),
                session_id: session.clone(),
                sequence: 1,
                timestamp_ms: 10,
                source: TimelineSource::User,
                kind: vibex_core::TimelineItemKind::UserMessage,
                correlation_id: None,
                provider_correlation_id: None,
                redaction_state: TimelineRedactionState::None,
                execution_attribution: None,
                payload_depth: vibex_core::TimelinePayloadDepth::Detail,
                payload: TimelinePayload::UserMessage(UserMessagePayload {
                    text: "look at these screenshots".into(),
                    attachments: vec![
                        vibex_core::MessageAttachment {
                            label: "shot-a.jpg".into(),
                            mime_type: Some("image/jpeg".into()),
                            uri: Some(data_uri.clone()),
                            inline_text_offset: Some(0),
                        },
                        vibex_core::MessageAttachment {
                            label: "shot-dup.jpg".into(),
                            mime_type: Some("image/jpeg".into()),
                            uri: Some(data_uri.clone()),
                            inline_text_offset: None,
                        },
                        vibex_core::MessageAttachment {
                            label: "notes.md".into(),
                            mime_type: Some("text/markdown".into()),
                            uri: Some("/work/notes.md".into()),
                            inline_text_offset: None,
                        },
                    ],
                    ..Default::default()
                }),
            }]
        };

        // Fallback when no clipboard cache bucket is configured keeps the inline data URI.
        let fallback = PreparedTimeline::prepare_with_older_in(
            session.clone(),
            make_items(),
            false,
            false,
            None,
            None,
            None,
            false,
            ReasoningDisplayMode::LatestAtBottom,
            None,
        )
        .await
        .expect("fallback preparation");
        let TimelinePayload::UserMessage(fallback_msg) = &fallback.timeline.items[0].payload else {
            panic!("expected UserMessage");
        };
        assert_eq!(
            fallback_msg.attachments[0].uri.as_deref(),
            Some(data_uri.as_str())
        );

        // With a clipboard bucket configured, local timeline loads materialize
        // inline data:image/... attachments off the UI thread into content-addressed files.
        let home = tempfile::tempdir().expect("temp home");
        let bucket = home.path().join("clipboard-attachments");
        let materialized = PreparedTimeline::prepare_with_older_in(
            session.clone(),
            make_items(),
            false,
            false,
            None,
            None,
            None,
            false,
            ReasoningDisplayMode::LatestAtBottom,
            Some(bucket.clone()),
        )
        .await
        .expect("materialized preparation");
        let TimelinePayload::UserMessage(msg) = &materialized.timeline.items[0].payload else {
            panic!("expected UserMessage");
        };
        let uri_a = msg.attachments[0].uri.as_deref().expect("rewritten uri a");
        let uri_dup = msg.attachments[1]
            .uri
            .as_deref()
            .expect("rewritten uri dup");
        assert!(
            uri_a.starts_with("file://"),
            "expected file:// URI: {uri_a}"
        );
        assert_eq!(
            uri_a, uri_dup,
            "identical image payloads must deduplicate to one content-addressed file"
        );
        let parsed = url::Url::parse(uri_a).expect("valid file url");
        let disk_path = parsed.to_file_path().expect("file path");
        assert!(disk_path.starts_with(&bucket));
        assert_eq!(
            std::fs::read(&disk_path).expect("read cached jpeg"),
            jpeg_bytes
        );
        // Non-image attachments remain untouched.
        assert_eq!(msg.attachments[2].uri.as_deref(), Some("/work/notes.md"));
    }
}
