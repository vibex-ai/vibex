use super::*;

pub(in crate::app) fn goal_phase_label(phase: GoalPhase) -> String {
    match phase {
        GoalPhase::Active => locale::text("Active", "进行中", "進行中").to_string(),
        GoalPhase::Paused => locale::text("Paused", "已暂停", "已暫停").to_string(),
        GoalPhase::Blocked => locale::text("Blocked", "已阻塞", "已阻塞").to_string(),
        GoalPhase::UsageLimited => {
            locale::text("Usage limited", "额度受限", "額度受限").to_string()
        }
        GoalPhase::BudgetLimited => {
            locale::text("Budget limited", "预算耗尽", "預算耗盡").to_string()
        }
        GoalPhase::Complete => locale::text("Complete", "已完成", "已完成").to_string(),
        GoalPhase::Unknown => locale::text("Unknown", "未知", "未知").to_string(),
    }
}

pub(in crate::app) fn format_goal_duration(seconds: i64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    format!("{}h", minutes / 60)
}

pub(in crate::app) fn timeline_items_resident_bytes(items: &[TimelineItem]) -> usize {
    items
        .iter()
        .map(timeline_item_resident_bytes)
        .fold(0_usize, usize::saturating_add)
}

pub(in crate::app) fn timeline_item_resident_bytes(item: &TimelineItem) -> usize {
    let option_len = |value: &Option<String>| value.as_ref().map_or(0, String::len);
    let raw_extension_len = |extension: &Option<vibex_core::AgentEventRawExtension>| {
        extension.as_ref().map_or(0, |extension| {
            extension
                .content_blocks
                .iter()
                .map(|block| {
                    block
                        .block_type
                        .len()
                        .saturating_add(block.summary.len())
                        .saturating_add(option_len(&block.mime_type))
                        .saturating_add(option_len(&block.data))
                        .saturating_add(option_len(&block.uri))
                })
                .chain(extension.raw_input.iter().map(String::len))
                .chain(extension.raw_output.iter().map(|output| output.text.len()))
                .chain(extension.display_output.iter().map(String::len))
                .chain(
                    extension
                        .full_detail
                        .iter()
                        .map(|detail| detail.text_bytes()),
                )
                .chain(
                    extension
                        .locations
                        .iter()
                        .map(|location| location.uri.len()),
                )
                .chain(
                    extension
                        .meta
                        .iter()
                        .map(|(key, value)| key.len().saturating_add(value.len())),
                )
                .fold(0_usize, usize::saturating_add)
        })
    };
    let payload_bytes = match &item.payload {
        TimelinePayload::UserMessage(message) => message.text.len().saturating_add(
            message
                .attachments
                .iter()
                .map(|attachment| {
                    attachment
                        .label
                        .len()
                        .saturating_add(option_len(&attachment.mime_type))
                        .saturating_add(option_len(&attachment.uri))
                })
                .sum::<usize>(),
        ),
        TimelinePayload::AgentMessageDelta(delta) => delta.text_delta.len(),
        TimelinePayload::AgentMessage(message) => message.text.len(),
        TimelinePayload::Reasoning(reasoning) => reasoning.text.len(),
        TimelinePayload::Plan(plan) => plan.title.len().saturating_add(
            plan.steps
                .iter()
                .map(|step| step.title.len())
                .sum::<usize>(),
        ),
        TimelinePayload::Goal(goal) => goal
            .goal
            .as_ref()
            .map(|snapshot| {
                snapshot.objective.len().saturating_add(
                    snapshot
                        .blocked_reason
                        .as_ref()
                        .map(|reason| reason.message.len())
                        .unwrap_or_default(),
                )
            })
            .unwrap_or_default()
            .saturating_add(goal.message.as_deref().map(str::len).unwrap_or_default()),
        TimelinePayload::ToolCall(tool) => tool
            .tool_call_id
            .len()
            .saturating_add(tool.tool_name.len())
            .saturating_add(tool.summary.len())
            .saturating_add(option_len(&tool.input_summary))
            .saturating_add(option_len(&tool.output_summary))
            .saturating_add(raw_extension_len(&tool.raw_extension)),
        TimelinePayload::Command(command) => command
            .command
            .len()
            .saturating_add(option_len(&command.cwd))
            .saturating_add(option_len(&command.output_summary))
            .saturating_add(raw_extension_len(&command.raw_extension)),
        TimelinePayload::FileOperation(operation) => operation
            .path
            .len()
            .saturating_add(operation.summary.len())
            .saturating_add(option_len(&operation.old_text))
            .saturating_add(option_len(&operation.new_text))
            .saturating_add(operation.patch.as_ref().map_or(0, |patch| patch.text.len()))
            .saturating_add(raw_extension_len(&operation.raw_extension)),
        TimelinePayload::WebSearch(search) => search
            .query
            .len()
            .saturating_add(option_len(&search.result_summary))
            .saturating_add(raw_extension_len(&search.raw_extension)),
        TimelinePayload::TodoUpdate(todo) => todo
            .title
            .len()
            .saturating_add(
                todo.items
                    .iter()
                    .map(|item| item.title.len())
                    .sum::<usize>(),
            )
            .saturating_add(raw_extension_len(&todo.raw_extension)),
        TimelinePayload::Collaboration(collaboration) => collaboration
            .action
            .len()
            .saturating_add(collaboration.summary.len())
            .saturating_add(option_len(&collaboration.agent_label))
            .saturating_add(raw_extension_len(&collaboration.raw_extension)),
        TimelinePayload::ImageGeneration(image) => image
            .summary
            .len()
            .saturating_add(option_len(&image.mime_type))
            .saturating_add(option_len(&image.image_reference))
            .saturating_add(raw_extension_len(&image.raw_extension)),
        TimelinePayload::GitNotice(notice) => notice.summary.len(),
        TimelinePayload::SystemNotice(notice) => notice.message.len(),
        TimelinePayload::PermissionRequest(request) => request
            .id
            .as_str()
            .len()
            .saturating_add(request.session_id.as_str().len())
            .saturating_add(
                request
                    .project_id
                    .as_ref()
                    .map_or(0, |id| id.as_str().len()),
            )
            .saturating_add(
                request
                    .workspace_id
                    .as_ref()
                    .map_or(0, |id| id.as_str().len()),
            )
            .saturating_add(option_len(&request.provider_request_id))
            .saturating_add(request.title.len())
            .saturating_add(
                request
                    .details
                    .iter()
                    .map(|detail| detail.label.len().saturating_add(detail.value.len()))
                    .sum::<usize>(),
            ),
        TimelinePayload::PermissionResolution(resolution) => resolution
            .request_id
            .as_str()
            .len()
            .saturating_add(resolution.session_id.as_str().len())
            .saturating_add(
                resolution
                    .responder_device_id
                    .as_ref()
                    .map_or(0, |id| id.as_str().len()),
            )
            .saturating_add(option_len(&resolution.provider_resolution_id))
            .saturating_add(option_len(&resolution.note)),
        TimelinePayload::ElicitationRequest(request) => request
            .id
            .as_str()
            .len()
            .saturating_add(request.session_id.as_str().len())
            .saturating_add(option_len(&request.provider_request_id))
            .saturating_add(option_len(&request.tool_call_id))
            .saturating_add(request.message.len())
            .saturating_add(option_len(&request.title))
            .saturating_add(option_len(&request.description))
            .saturating_add(
                request
                    .fields
                    .iter()
                    .map(|field| {
                        field
                            .id
                            .len()
                            .saturating_add(field.title.len())
                            .saturating_add(option_len(&field.description))
                            .saturating_add(elicitation_field_kind_resident_bytes(&field.kind))
                    })
                    .sum::<usize>(),
            ),
        TimelinePayload::ElicitationResolution(resolution) => resolution
            .request_id
            .as_str()
            .len()
            .saturating_add(resolution.session_id.as_str().len())
            .saturating_add(
                resolution
                    .answers
                    .iter()
                    .map(|(field_id, answer)| {
                        field_id
                            .len()
                            .saturating_add(elicitation_answer_resident_bytes(answer))
                    })
                    .sum::<usize>(),
            )
            .saturating_add(
                resolution
                    .responder_device_id
                    .as_ref()
                    .map_or(0, |id| id.as_str().len()),
            ),
        TimelinePayload::Retry(retry) => retry
            .reason
            .as_ref()
            .map_or(0, String::len)
            .saturating_add(retry.attempt.map_or(0, |value| value.to_string().len()))
            .saturating_add(
                retry
                    .max_attempts
                    .map_or(0, |value| value.to_string().len()),
            ),
        TimelinePayload::UiSurface(surface) => surface
            .surface_id
            .as_str()
            .len()
            .saturating_add(surface.title.len())
            .saturating_add(option_len(&surface.subtitle))
            .saturating_add(surface.origin_label.len())
            .saturating_add(surface.fallback_markdown.len())
            .saturating_add(
                surface
                    .spec
                    .as_ref()
                    .map_or(0, |spec| spec.node_count().saturating_mul(128)),
            ),
        TimelinePayload::UiSurfaceAction(action) => action
            .surface_id
            .as_str()
            .len()
            .saturating_add(option_len(&action.action_id))
            .saturating_add(option_len(&action.label))
            .saturating_add(option_len(&action.reason))
            .saturating_add(action.summary.len()),
        TimelinePayload::Error(error) => error.code.len().saturating_add(error.message.len()),
    };
    std::mem::size_of::<TimelineItem>()
        .saturating_add(item.id.as_str().len())
        .saturating_add(item.session_id.as_str().len())
        .saturating_add(
            item.correlation_id
                .as_ref()
                .map_or(0, |id| id.as_str().len()),
        )
        .saturating_add(option_len(&item.provider_correlation_id))
        .saturating_add(
            item.execution_attribution
                .as_ref()
                .map_or(0, |attribution| {
                    attribution
                        .agent_label
                        .len()
                        .saturating_add(attribution.auth_source_label.len())
                        .saturating_add(attribution.model_label.len())
                }),
        )
        .saturating_add(payload_bytes)
}

pub(in crate::app) fn elicitation_field_kind_resident_bytes(kind: &ElicitationFieldKind) -> usize {
    let option_string_len = |value: &Option<String>| value.as_ref().map_or(0, String::len);
    let option_bytes = |options: &[vibex_core::ElicitationOption]| {
        options
            .iter()
            .map(|option| {
                option
                    .value
                    .len()
                    .saturating_add(option.title.len())
                    .saturating_add(option_string_len(&option.description))
            })
            .sum::<usize>()
    };
    match kind {
        ElicitationFieldKind::Text {
            pattern,
            default,
            options,
            ..
        } => option_string_len(pattern)
            .saturating_add(option_string_len(default))
            .saturating_add(option_bytes(options)),
        ElicitationFieldKind::Number {
            minimum,
            maximum,
            default,
        } => option_string_len(minimum)
            .saturating_add(option_string_len(maximum))
            .saturating_add(option_string_len(default)),
        ElicitationFieldKind::Integer { .. } => 0,
        ElicitationFieldKind::Boolean { .. } => 0,
        ElicitationFieldKind::MultiSelect {
            options, default, ..
        } => default
            .iter()
            .map(String::len)
            .sum::<usize>()
            .saturating_add(option_bytes(options)),
        ElicitationFieldKind::Unsupported { schema_type } => schema_type.len(),
    }
}

pub(in crate::app) fn elicitation_answer_resident_bytes(
    answer: &vibex_core::ElicitationAnswerValue,
) -> usize {
    match answer {
        vibex_core::ElicitationAnswerValue::String(value)
        | vibex_core::ElicitationAnswerValue::Number(value) => value.len(),
        vibex_core::ElicitationAnswerValue::Integer(_)
        | vibex_core::ElicitationAnswerValue::Boolean(_) => 0,
        vibex_core::ElicitationAnswerValue::StringArray(values) => {
            values.iter().map(String::len).sum()
        }
    }
}

pub(in crate::app) fn timeline_conversation_turn_resident_bytes(
    turn: &TimelineConversationTurn,
) -> usize {
    let row_bytes = |row: &TimelineRow| {
        row.id
            .len()
            .saturating_add(row.item_ids.iter().map(String::len).sum::<usize>())
            .saturating_add(row.turn_id.as_ref().map_or(0, String::len))
            .saturating_add(row.title.len())
            .saturating_add(row.body.len())
            .saturating_add(row.runtime_attribution.as_ref().map_or(0, String::len))
            .saturating_add(row.file_path.as_ref().map_or(0, String::len))
    };
    turn.id
        .len()
        .saturating_add(turn.runtime_attribution.as_ref().map_or(0, String::len))
        .saturating_add(turn.live_status.as_ref().map_or(0, String::len))
        .saturating_add(turn.user_row.as_ref().map_or(0, row_bytes))
        .saturating_add(
            turn.process_rows
                .iter()
                .map(row_bytes)
                .fold(0_usize, usize::saturating_add),
        )
        .saturating_add(turn.conclusion_row.as_ref().map_or(0, row_bytes))
        .saturating_add(
            turn.process_activity_groups
                .iter()
                .map(|group| group.id.len())
                .sum::<usize>(),
        )
        .saturating_add(
            turn.process_activity_groups_with_commands
                .iter()
                .chain(turn.process_activity_groups_with_file_operations.iter())
                .chain(
                    turn.process_activity_groups_with_commands_and_file_operations
                        .iter(),
                )
                .map(|group| group.id.len())
                .sum::<usize>(),
        )
}

pub(in crate::app) fn timeline_process_activity_groups_for_display(
    turn: &TimelineConversationTurn,
    enhanced_command_display: bool,
) -> &[TimelineProcessActivityGroup] {
    // File details choose their renderer inside the group; they do not break
    // the surrounding activity run. Enhanced commands retain their approval card.
    if enhanced_command_display {
        &turn.process_activity_groups_with_file_operations
    } else {
        &turn.process_activity_groups_with_commands_and_file_operations
    }
}

/// The rows one expanded process group's body stands for.
///
/// A group's own range is the projection's, not the unit's: the unit spans the
/// same rows today, but a body built during prepaint only has the group's id, so
/// this is the lookup that keeps it from re-deriving the whole unit walk.
pub(in crate::app) fn timeline_group_body_rows<'a>(
    turn: &'a TimelineConversationTurn,
    group_id: &str,
    enhanced_command_display: bool,
) -> Option<&'a [TimelineRow]> {
    let group = timeline_process_activity_groups_for_display(turn, enhanced_command_display)
        .iter()
        .find(|group| group.id == group_id)?;
    turn.process_rows.get(group.start_row..group.end_row)
}

/// Where one sidebar session row belongs, for the move-selection comparisons.
///
/// Two rows may be moved together when both halves agree: the project scope the
/// sidebar projection places them in, and the project the session itself belongs
/// to. The comparison runs once per candidate row of every selected row, so it
/// reads a map built once instead of rebuilding the projection each time.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(in crate::app) struct SidebarRowScope {
    pub(in crate::app) project_scope: Option<String>,
    pub(in crate::app) project_id: ProjectId,
}

/// One project's slice of a shift/ctrl multi-selection.
///
/// The slice is what a drag from one of the project's rows carries, and what the
/// batch commands of its row menus act on. Both answers are the same for every
/// row of the project, so the slice is resolved once and shared for the rest of
/// the frame.
pub(in crate::app) struct SidebarSelectionSlice {
    /// The rows a drag from this project carries, in sidebar order.
    pub(in crate::app) items: Vec<SidebarOrganizationItem>,
    /// The sessions among them, in the same order.
    pub(in crate::app) session_ids: Rc<Vec<String>>,
    /// The groups the sessions could join, when they share one Worktree.
    pub(in crate::app) group_candidates: Vec<(String, String)>,
    /// Whether any of the sessions already belongs to a group.
    pub(in crate::app) has_group_members: bool,
    /// Whether every one of them is already being deleted.
    pub(in crate::app) deletion_pending: bool,
    /// Whether every one of them is already being archived.
    pub(in crate::app) archive_pending: bool,
    /// Whether every one of them has auto continue on.
    pub(in crate::app) auto_continue_enabled: bool,
    /// Whether any of them has auto continue paused.
    pub(in crate::app) auto_continue_paused: bool,
    /// Whether every one of them is pinned.
    pub(in crate::app) pinned: bool,
}

/// The shift/ctrl multi-selection resolved for the rows of one frame.
///
/// Resolving a slice walks the placement tree and the session list for every
/// candidate row, and the sidebar asks for one on every row it paints. With a
/// large selection that cost `rows × selection × projection` in a single frame,
/// which is what took the frame rate to single digits the moment a
/// multi-selection was made. One frame resolves each project once and shares the
/// answer with the rest of its rows.
#[derive(Default)]
pub(in crate::app) struct SidebarSelectionIndex {
    /// The selection the entries describe, so a change made between frames
    /// rebuilds them instead of serving a stale answer.
    pub(in crate::app) selection: BTreeSet<SidebarOrganizationItem>,
    /// The session the workbench shows, which joins the selection while one is
    /// on screen.
    pub(in crate::app) current_session: Option<String>,
    /// Whether the resolved entries below belong to this index.
    pub(in crate::app) built: bool,
    /// Session id → the scope its row is compared by.
    pub(in crate::app) scopes: BTreeMap<String, SidebarRowScope>,
    /// The selection as the sidebar paints it: the move set plus the open
    /// session's row, in the order a drag lists them.
    pub(in crate::app) effective: Vec<SidebarOrganizationItem>,
    /// The same rows, for membership tests.
    pub(in crate::app) effective_members: BTreeSet<SidebarOrganizationItem>,
    /// The selected sessions, for the group the selection could become.
    pub(in crate::app) selected_sessions: BTreeSet<String>,
    /// The selection as one group; `Some(None)` is a resolved "it cannot".
    pub(in crate::app) group_creation: Option<Option<(String, String, Vec<String>)>>,
    /// One project's slice, by the scope its rows share.
    pub(in crate::app) slices: HashMap<SidebarRowScope, Rc<SidebarSelectionSlice>>,
    /// The slice of a selection of project rows.
    pub(in crate::app) project_slice: Option<Rc<SidebarSelectionSlice>>,
}

/// Inputs that `conversation_turns` depends on. Timeline identity/content fields
/// also let the cache prove that a change was append-only before reusing its
/// completed prefix.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::app) struct ConversationTurnsCacheKey {
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) timeline_revision: u64,
    pub(in crate::app) item_count: usize,
    pub(in crate::app) end_sequence: Option<i64>,
    pub(in crate::app) session_state: Option<AgentSessionState>,
    pub(in crate::app) agent_turn_pending: bool,
    pub(in crate::app) pending_edit: Option<(VibexSessionId, i64, i64)>,
    /// The unsent rows the projection appended, in the order it appended them.
    ///
    /// Every one of them is part of the shape a cached turn list was built
    /// with, so appending another send, retiring a confirmed one, or dropping a
    /// refused one all have to miss the cache.
    pub(in crate::app) optimistic_messages: Vec<(VibexSessionId, String, i64)>,
    pub(in crate::app) reasoning_display_mode: ReasoningDisplayMode,
    /// Where the window's leading turn begins, when a read placed it. A read
    /// that lands one changes the projection without moving a single item.
    pub(in crate::app) leading_turn_start: Option<TimelineTurnStart>,
}

pub(in crate::app) fn conversation_turn_start_index(
    turn: &TimelineConversationTurn,
    items: &[TimelineItem],
) -> Option<usize> {
    if let Some(sequence) = turn.user_row.as_ref().map(|row| row.first_sequence) {
        return items
            .binary_search_by_key(&sequence, |item| item.sequence)
            .ok();
    }

    if let Some(item_id) = turn.id.strip_prefix("turn:continuation:") {
        return items.iter().position(|item| item.id.as_str() == item_id);
    }

    let sequence = turn
        .process_rows
        .iter()
        .chain(turn.conclusion_row.iter())
        .map(|row| row.first_sequence)
        .min()?;
    items
        .binary_search_by_key(&sequence, |item| item.sequence)
        .ok()
}

/// Rebuild only the final real turn after an append-only timeline update. The
/// prefix is shared by `Rc`, so a GPUI frame holding the previous projection
/// cannot force a deep clone of the whole conversation.
pub(in crate::app) fn refresh_conversation_turns_cache_incrementally(
    cache: &mut Rc<Vec<Rc<TimelineConversationTurn>>>,
    previous_key: &ConversationTurnsCacheKey,
    next_key: &ConversationTurnsCacheKey,
    timeline: &TimelineModel,
) -> bool {
    if previous_key.session_id != next_key.session_id
        || next_key.session_id != timeline.session_id
        || previous_key.reasoning_display_mode != next_key.reasoning_display_mode
        || previous_key.pending_edit.is_some()
        || next_key.pending_edit.is_some()
        || !previous_key.optimistic_messages.is_empty()
        || !next_key.optimistic_messages.is_empty()
        || previous_key.item_count > next_key.item_count
        || next_key.item_count != timeline.items.len()
        // A prefix kept from the cache still carries the projection it was
        // built with, so a read that moved the leading turn's anchor has to
        // rebuild rather than splice.
        || previous_key.leading_turn_start != next_key.leading_turn_start
    {
        return false;
    }

    let append_only = if previous_key.item_count < next_key.item_count {
        previous_key.item_count > 0
            && previous_key.end_sequence
                == timeline
                    .items
                    .get(previous_key.item_count - 1)
                    .map(|item| item.sequence)
    } else {
        previous_key.item_count == next_key.item_count
            && previous_key.timeline_revision == next_key.timeline_revision
    };
    if !append_only || cache.is_empty() {
        return false;
    }

    let Some((turn_index, start_index)) =
        cache.iter().enumerate().rev().find_map(|(index, turn)| {
            conversation_turn_start_index(turn, &timeline.items).map(|start| (index, start))
        })
    else {
        return false;
    };
    let suffix = timeline_conversation_turns_with_leading_turn_start(
        &timeline.items[start_index..],
        next_key.session_state,
        next_key.agent_turn_pending,
        next_key.reasoning_display_mode,
        // Only a suffix that begins at the window's own leading turn has a
        // missing opening row to place; a later turn starts inside the suffix.
        if turn_index == 0 {
            next_key.leading_turn_start
        } else {
            None
        },
    );
    let mut suffix = suffix;
    suffix.iter_mut().for_each(nest_subagent_rows);
    let Some(first_suffix) = suffix.first() else {
        return false;
    };
    if first_suffix.id != cache[turn_index].id {
        return false;
    }

    let mut turns = cache[..turn_index].to_vec();
    turns.extend(suffix.into_iter().map(Rc::new));
    *cache = Rc::new(turns);
    true
}

/// Keep the virtual-list renderer pointed at the current projection without
/// keeping an `Rc` alias alive while a streaming turn is mutated. The alias is
/// detached for the duration of the append so `Rc::make_mut` can update the
/// active turn in place instead of cloning its growing body.
pub(in crate::app) fn with_detached_conversation_turns_render_cache<T>(
    cache: &mut Rc<Vec<Rc<TimelineConversationTurn>>>,
    render_cache: &Rc<RefCell<Rc<Vec<Rc<TimelineConversationTurn>>>>>,
    update: impl FnOnce(&mut Rc<Vec<Rc<TimelineConversationTurn>>>) -> T,
) -> T {
    *render_cache.borrow_mut() = Rc::new(Vec::new());
    let result = update(cache);
    *render_cache.borrow_mut() = cache.clone();
    result
}

pub(in crate::app) struct AgentStreamingDeltaUpdate {
    pub(in crate::app) item_id: String,
    pub(in crate::app) sequence: i64,
    pub(in crate::app) timestamp_ms: i64,
    pub(in crate::app) text: String,
    pub(in crate::app) conclusion: bool,
    pub(in crate::app) runtime_attribution: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct StreamingRowStateCache {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) row_id: String,
    pub(in crate::app) body_len: usize,
    /// The row body's character count, when the streaming path knows it.
    ///
    /// The output estimate grows by characters, and a row that a coalesced run
    /// replaces carries its whole text — so the count the previous update left
    /// here is what saves each new one from scanning the text it replaces.
    /// `None` means the count has to be derived from the body once.
    pub(in crate::app) body_chars: Option<usize>,
}

pub(in crate::app) struct AgentStreamingCacheUpdate {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) row_id: String,
    pub(in crate::app) previous_body_len: usize,
    pub(in crate::app) body_len: usize,
    pub(in crate::app) output_char_delta: usize,
}

pub(in crate::app) fn timeline_item_runtime_attribution(item: &TimelineItem) -> Option<String> {
    item.execution_attribution.as_ref().map(|attribution| {
        format!(
            "{} · {} · {}",
            attribution.agent_label, attribution.auth_source_label, attribution.model_label
        )
    })
}

pub(in crate::app) fn timeline_live_event_is_well_formed(event: &TimelineLiveEvent) -> bool {
    event.sequence == event.item.sequence && event.session_id == event.item.session_id
}

pub(in crate::app) fn timeline_live_event_updates_sidebar_timestamp(
    event: &TimelineLiveEvent,
) -> bool {
    if !timeline_live_event_is_well_formed(event) {
        return false;
    }
    match &event.item.payload {
        // Streaming deltas are presentation buffers. Updating the sidebar's
        // sort key for every chunk makes unrelated sessions repaint while the
        // active Agent is thinking or writing.
        TimelinePayload::AgentMessageDelta(_) => false,
        TimelinePayload::Reasoning(reasoning) => reasoning.is_final,
        _ => true,
    }
}

pub(in crate::app) fn agent_streaming_delta_updates(
    events: &[TimelineLiveEvent],
) -> Option<Vec<AgentStreamingDeltaUpdate>> {
    let mut updates = Vec::with_capacity(events.len());
    for event in events {
        if !timeline_live_event_is_well_formed(event) {
            return None;
        }
        let TimelinePayload::AgentMessageDelta(delta) = &event.item.payload else {
            return None;
        };
        // A subagent's words go under its card, which only the projection
        // places; they never extend the main conversation's row in place.
        if delta.text_delta.contains("Reconnecting... ")
            || event.item.subagent_parent_ref().is_some()
        {
            return None;
        }
        updates.push(AgentStreamingDeltaUpdate {
            item_id: event.item.id.to_string(),
            sequence: event.sequence,
            timestamp_ms: event.item.timestamp_ms,
            text: delta.text_delta.clone(),
            conclusion: delta.phase == Some(AgentMessagePhase::FinalAnswer),
            runtime_attribution: timeline_item_runtime_attribution(&event.item),
        });
    }
    updates
        .windows(2)
        .all(|pair| {
            pair[1].sequence == pair[0].sequence.saturating_add(1)
                && pair[1].conclusion == pair[0].conclusion
        })
        .then_some(updates)
}

pub(in crate::app) fn agent_text_append_batch(events: &[TimelineLiveEvent]) -> bool {
    !events.is_empty()
        && events.iter().all(|event| {
            matches!(
                &event.item.payload,
                TimelinePayload::AgentMessageDelta(_) | TimelinePayload::AgentMessage(_)
            )
        })
}

pub(in crate::app) fn update_unread_agent_completions(
    unread_session_ids: &mut BTreeSet<String>,
    unread_message_counts: &mut BTreeMap<String, usize>,
    completion_watermarks: &mut BTreeMap<String, i64>,
    selected_session_id: Option<&VibexSessionId>,
    events: &[TimelineLiveEvent],
) -> bool {
    let mut changed = false;
    for event in events {
        if !timeline_live_event_is_well_formed(event) {
            continue;
        }
        if !matches!(
            &event.item.payload,
            TimelinePayload::AgentMessage(message) if message.is_final
        ) {
            continue;
        }
        let session_id = event.session_id.as_str().to_string();
        // The live stream and the polling fallback both deliver the same
        // committed item, so the final answer that ended while its session was
        // on screen can arrive a second time after the reader has switched
        // away. That replay is not a second completion: a final answer this
        // session has already accounted for — watched end, or already badged —
        // leaves the mark alone. Only an answer past the watermark can raise
        // the dot or increment the unread count.
        if completion_watermarks
            .get(&session_id)
            .is_some_and(|watermark| event.sequence <= *watermark)
        {
            continue;
        }
        completion_watermarks.insert(session_id.clone(), event.sequence);
        if selected_session_id == Some(&event.session_id) {
            continue;
        }
        unread_session_ids.insert(session_id.clone());
        let entry = unread_message_counts.entry(session_id).or_insert(0);
        *entry = entry.saturating_add(1);
        changed = true;
    }
    changed
}

pub(in crate::app) fn mark_agent_session_read(
    unread_session_ids: &mut BTreeSet<String>,
    unread_message_counts: &mut BTreeMap<String, usize>,
    session_id: &VibexSessionId,
) -> bool {
    let removed_id = unread_session_ids.remove(session_id.as_str());
    let removed_count = unread_message_counts.remove(session_id.as_str()).is_some();
    removed_id || removed_count
}

/// Whether a session's row should still ask the reader for an answer.
///
/// The index of unresolved requests is built from the live stream, so it can
/// outlive the card it describes: an interrupt cancels the Agent's native
/// callback without appending a resolution item, and the request stays
/// `Pending` in the transcript. The persisted state is the tie-breaker. A
/// session parked on the user reads `NeedsInput`, and a card that arrives
/// while the provider turn is still streaming leaves the state `Running`; only
/// those two states can still be waiting on an answer. A session that settled,
/// failed, or closed has moved past the card whatever the stream said, and its
/// row must report that instead of asking forever.
pub(in crate::app) fn session_awaits_user_input(
    state: AgentSessionState,
    pending_user_request_ids: &BTreeMap<String, BTreeSet<String>>,
    session_id: &str,
) -> bool {
    state == AgentSessionState::NeedsInput
        || (state == AgentSessionState::Running
            && pending_user_request_ids.contains_key(session_id))
}

/// Tracks the approval and input requests a session is still waiting on.
///
/// The request timeline item arrives while the provider turn is still open, so
/// it is the earliest reliable signal that the Agent stopped working and needs
/// the user. Resolutions arrive as their own items; a session leaves the index
/// once every request it was asked has been answered. A new prompt also
/// supersedes whatever the previous turn left unanswered: the user typed past
/// the card, so the request can no longer be the row's live question. A steer
/// joins the turn already running and does not supersede anything.
pub(in crate::app) fn update_pending_user_requests(
    pending: &mut BTreeMap<String, BTreeSet<String>>,
    events: &[TimelineLiveEvent],
) -> bool {
    let mut changed = false;
    for event in events {
        if !timeline_live_event_is_well_formed(event) {
            continue;
        }
        let session_id = event.session_id.as_str();
        match &event.item.payload {
            TimelinePayload::PermissionRequest(request)
                if request.status == vibex_core::PermissionRequestStatus::Pending =>
            {
                changed |= pending
                    .entry(session_id.to_string())
                    .or_default()
                    .insert(request.id.to_string());
            }
            TimelinePayload::ElicitationRequest(request)
                if request.status == vibex_core::ElicitationRequestStatus::Pending =>
            {
                changed |= pending
                    .entry(session_id.to_string())
                    .or_default()
                    .insert(request.id.to_string());
            }
            TimelinePayload::PermissionResolution(resolution) => {
                changed |= resolve_pending_user_request(
                    pending,
                    session_id,
                    resolution.request_id.as_str(),
                );
            }
            TimelinePayload::ElicitationResolution(resolution) => {
                changed |= resolve_pending_user_request(
                    pending,
                    session_id,
                    resolution.request_id.as_str(),
                );
            }
            TimelinePayload::UiSurface(surface) => {
                if surface.status == vibex_core::UiSurfaceStatus::Waiting {
                    changed |= pending
                        .entry(session_id.to_string())
                        .or_default()
                        .insert(surface.surface_id.to_string());
                } else {
                    changed |= resolve_pending_user_request(
                        pending,
                        session_id,
                        surface.surface_id.as_str(),
                    );
                }
            }
            TimelinePayload::UiSurfaceAction(action) => {
                changed |=
                    resolve_pending_user_request(pending, session_id, action.surface_id.as_str());
            }
            TimelinePayload::UserMessage(message)
                if message.delivery != vibex_core::UserMessageDelivery::Steer =>
            {
                changed |= pending.remove(session_id).is_some();
            }
            _ => {}
        }
    }
    changed
}

pub(in crate::app) fn resolve_pending_user_request(
    pending: &mut BTreeMap<String, BTreeSet<String>>,
    session_id: &str,
    request_id: &str,
) -> bool {
    let Some(requests) = pending.get_mut(session_id) else {
        return false;
    };
    let removed = requests.remove(request_id);
    if requests.is_empty() {
        pending.remove(session_id);
    }
    removed
}

/// Replaces one session's entry from an authoritative timeline, so a lagged
/// stream cannot leave a resolved request looking unanswered.
///
/// The entry is scoped to the live turn: an authoritative read is the client's
/// chance to drop a request an earlier turn left behind, which the live stream
/// alone cannot do because the runtime cancels an abandoned callback without
/// appending a resolution item.
pub(in crate::app) fn reset_pending_user_requests(
    pending: &mut BTreeMap<String, BTreeSet<String>>,
    session_id: &VibexSessionId,
    items: &[TimelineItem],
) {
    let requests = vibex_desktop_model::live_turn_pending_permission_ids(items);
    if requests.is_empty() {
        pending.remove(session_id.as_str());
    } else {
        pending.insert(session_id.as_str().to_string(), requests);
    }
}

pub(in crate::app) fn record_timeline_row_endpoint(item_ids: &mut Vec<String>, item_id: String) {
    match item_ids.len() {
        0 => item_ids.push(item_id),
        1 if item_ids[0] != item_id => item_ids.push(item_id),
        1 => {}
        _ if item_ids.last() != Some(&item_id) => {
            item_ids.truncate(2);
            item_ids[1] = item_id;
        }
        _ => {}
    }
}

pub(in crate::app) fn append_agent_streaming_deltas_to_cache(
    cache: &mut Rc<Vec<Rc<TimelineConversationTurn>>>,
    state_cache: &mut Option<StreamingRowStateCache>,
    updates: &[AgentStreamingDeltaUpdate],
) -> Option<AgentStreamingCacheUpdate> {
    if updates.is_empty() {
        return None;
    }
    let last_turn = cache.last()?;
    let conclusion = updates.first()?.conclusion;
    let last_row = if conclusion {
        last_turn.conclusion_row.as_ref()?
    } else {
        last_turn.process_rows.last()?
    };
    if last_turn.complete
        || last_row.kind != TimelineRowKind::AgentMessage
        || last_row.subagent_parent_ref.is_some()
        || !last_row.streaming
        || last_row.conclusion != conclusion
        || updates.iter().any(|update| update.conclusion != conclusion)
        || updates
            .iter()
            .any(|update| update.runtime_attribution != last_row.runtime_attribution)
        || updates
            .first()
            .is_none_or(|update| update.sequence != last_row.last_sequence.saturating_add(1))
        || updates
            .windows(2)
            .any(|pair| pair[1].sequence != pair[0].sequence.saturating_add(1))
    {
        return None;
    }

    let turn_id = last_turn.id.clone();
    let row_id = last_row.id.clone();
    let previous_body_len = last_row.body.len();
    let output_char_delta = updates
        .iter()
        .map(|update| update.text.chars().count())
        .sum();

    let turns = Rc::make_mut(cache);
    let turn = Rc::make_mut(turns.last_mut().expect("cache was checked above"));
    let body_len = {
        let row = if conclusion {
            turn.conclusion_row
                .as_mut()
                .expect("streaming conclusion row was checked above")
        } else {
            turn.process_rows
                .last_mut()
                .expect("streaming process row was checked above")
        };
        for update in updates {
            row.body.push_str(&update.text);
            record_timeline_row_endpoint(&mut row.item_ids, update.item_id.clone());
            row.last_sequence = update.sequence;
            // As in the reasoning path: the same row the full projection would
            // build, reached without rebuilding it.
            row.timestamp_ms = update.timestamp_ms;
        }
        row.body.len()
    };
    turn.item_count = turn.item_count.saturating_add(updates.len());
    turn.ended_at_ms = updates.last().map(|update| update.timestamp_ms);
    for row in turn
        .user_row
        .iter_mut()
        .chain(turn.process_rows.iter_mut())
        .chain(turn.subagent_rows.values_mut().flatten())
        .chain(turn.conclusion_row.iter_mut())
    {
        row.turn_item_count = turn.item_count;
    }
    *state_cache = Some(StreamingRowStateCache {
        turn_id: turn_id.clone(),
        row_id: row_id.clone(),
        body_len,
        body_chars: None,
    });
    Some(AgentStreamingCacheUpdate {
        turn_id,
        row_id,
        previous_body_len,
        body_len,
        output_char_delta,
    })
}

/// Thought chunks arrive as individual timeline items, so a thinking stream
/// would otherwise reproject the whole in-flight turn once per chunk. Mirror
/// the agent-message streaming fast path: recognise a pure run of appended
/// non-final reasoning deltas so the cached turn can be extended in place.
pub(in crate::app) struct AgentReasoningDeltaUpdate {
    pub(in crate::app) item_id: String,
    pub(in crate::app) sequence: i64,
    pub(in crate::app) timestamp_ms: i64,
    pub(in crate::app) text: String,
    pub(in crate::app) runtime_attribution: Option<String>,
}

/// Whether one reasoning revision replaces the whole run the view holds.
///
/// A thought's chunks are folded onto the row the run began at, so the newest
/// text can arrive as a sequence the view already holds, carrying the run's
/// whole accumulation. Replacing that row's body is then exactly the edit a
/// projection would make. A run the view still holds as several rows is not
/// that shape — each of those rows contributes its own text, and only the
/// projection can rebuild the run from them — so the batch is left to it.
pub(in crate::app) fn reasoning_revision_replaces_the_run(
    items: &[TimelineItem],
    previous_end_sequence: Option<i64>,
    events: &[TimelineLiveEvent],
) -> bool {
    let [event] = events else {
        return false;
    };
    if previous_end_sequence != Some(event.sequence) {
        return false;
    }
    let TimelinePayload::Reasoning(reasoning) = &event.item.payload else {
        return false;
    };
    if reasoning.is_final {
        return false;
    }
    let mut run = items.iter().rev().take_while(|item| {
        matches!(&item.payload, TimelinePayload::Reasoning(reasoning) if !reasoning.is_final)
    });
    let Some(tail) = run.next() else {
        return false;
    };
    run.next().is_none()
        && tail.sequence == event.sequence
        && tail.provider_correlation_id == event.item.provider_correlation_id
}

pub(in crate::app) fn agent_reasoning_delta_updates(
    events: &[TimelineLiveEvent],
) -> Option<Vec<AgentReasoningDeltaUpdate>> {
    let mut updates = Vec::with_capacity(events.len());
    for event in events {
        if !timeline_live_event_is_well_formed(event) {
            return None;
        }
        let TimelinePayload::Reasoning(reasoning) = &event.item.payload else {
            return None;
        };
        if reasoning.is_final || event.item.subagent_parent_ref().is_some() {
            return None;
        }
        updates.push(AgentReasoningDeltaUpdate {
            item_id: event.item.id.to_string(),
            sequence: event.sequence,
            timestamp_ms: event.item.timestamp_ms,
            text: reasoning.text.clone(),
            runtime_attribution: timeline_item_runtime_attribution(&event.item),
        });
    }
    updates
        .windows(2)
        .all(|pair| pair[1].sequence == pair[0].sequence.saturating_add(1))
        .then_some(updates)
}

pub(in crate::app) fn append_agent_reasoning_deltas_to_cache(
    cache: &mut Rc<Vec<Rc<TimelineConversationTurn>>>,
    state_cache: &mut Option<StreamingRowStateCache>,
    reasoning_display_mode: ReasoningDisplayMode,
    previous_end_sequence: Option<i64>,
    updates: &[AgentReasoningDeltaUpdate],
) -> Option<AgentStreamingCacheUpdate> {
    let first = updates.first()?;
    let last_turn = cache.last()?;
    // `live_status` is only populated while the turn tail is a run of streaming
    // reasoning, which is exactly the state this append can extend.
    let live_status = last_turn.live_status.as_ref()?;
    // A thought's chunks are folded onto the row the run began at, so the
    // newest text can arrive as the sequence the view already holds instead of
    // the one above it. A revision replaces the row's body — its payload is the
    // whole accumulation, not the chunk that grew it — while a run of new
    // sequences is appended exactly as it arrives.
    let revision = updates.len() == 1 && previous_end_sequence == Some(first.sequence);
    if last_turn.complete
        || (!revision
            && previous_end_sequence.is_none_or(|end| end.saturating_add(1) != first.sequence))
        || updates
            .windows(2)
            .any(|pair| pair[1].sequence != pair[0].sequence.saturating_add(1))
    {
        return None;
    }

    let turn_id = last_turn.id.clone();
    let previous_sequence = if revision {
        first.sequence
    } else {
        first.sequence.saturating_sub(1)
    };
    let timeline_row = (reasoning_display_mode == ReasoningDisplayMode::Timeline)
        .then(|| {
            last_turn.process_rows.last().filter(|row| {
                row.kind == TimelineRowKind::Reasoning
                    && row.streaming
                    && row.subagent_parent_ref.is_none()
                    && row.last_sequence == previous_sequence
                    && updates
                        .iter()
                        .all(|update| update.runtime_attribution == row.runtime_attribution)
            })
        })
        .flatten();
    if reasoning_display_mode == ReasoningDisplayMode::Timeline && timeline_row.is_none() {
        return None;
    }
    // A revision rewrites the body of the row it names, so the run that row
    // describes has to be that row alone: a run the projection folded out of
    // several rows has each of them contributing text, and only a projection
    // can rebuild it from them.
    if revision && timeline_row.is_some_and(|row| row.item_ids.len() != 1) {
        return None;
    }
    let row_id =
        timeline_row.map_or_else(|| format!("reasoning-live:{turn_id}"), |row| row.id.clone());
    let previous_body_len = timeline_row.map_or_else(|| live_status.len(), |row| row.body.len());
    // The count the previous update left beside the row is what keeps a growing
    // thought from rescanning its own text on every chunk. A row whose state
    // was lost is counted once here and cached again below.
    let previous_body_chars = match (row_id.as_str(), state_cache.as_ref()) {
        (row_id, Some(state)) if state.row_id == row_id => state.body_chars,
        _ => None,
    }
    .unwrap_or_else(|| {
        timeline_row.map_or_else(
            || live_status.chars().count(),
            |row| row.body.chars().count(),
        )
    });
    let appended_chars = updates
        .iter()
        .map(|update| update.text.chars().count())
        .sum::<usize>();
    let output_char_delta = if revision {
        first
            .text
            .chars()
            .count()
            .saturating_sub(previous_body_chars)
    } else {
        appended_chars
    };

    let turns = Rc::make_mut(cache);
    let turn = Rc::make_mut(turns.last_mut().expect("cache was checked above"));
    if let Some(live_status) = turn.live_status.as_mut() {
        if revision {
            live_status.clear();
            live_status.push_str(&first.text);
        } else {
            for update in updates {
                live_status.push_str(&update.text);
            }
        }
    }
    let mut body_len = turn.live_status.as_ref().map_or(0, String::len);
    if reasoning_display_mode == ReasoningDisplayMode::Timeline
        && let Some(row) = turn.process_rows.last_mut()
    {
        if revision {
            row.body.clear();
            row.body.push_str(&first.text);
        } else {
            for update in updates {
                row.body.push_str(&update.text);
            }
        }
        record_timeline_row_endpoint(&mut row.item_ids, first.item_id.clone());
        row.last_sequence = first.sequence;
        // The row is stamped where it last spoke, exactly as the full
        // projection stamps it: this path exists to reach the same rows
        // without re-projecting the timeline.
        row.timestamp_ms = first.timestamp_ms;
        body_len = row.body.len();
    }
    if !revision {
        turn.item_count = turn.item_count.saturating_add(updates.len());
    }
    turn.ended_at_ms = updates.last().map(|update| update.timestamp_ms);
    for row in turn
        .user_row
        .iter_mut()
        .chain(turn.process_rows.iter_mut())
        .chain(turn.subagent_rows.values_mut().flatten())
        .chain(turn.conclusion_row.iter_mut())
    {
        row.turn_item_count = turn.item_count;
    }
    *state_cache = Some(StreamingRowStateCache {
        turn_id: turn_id.clone(),
        row_id: row_id.clone(),
        body_len,
        body_chars: Some(if revision {
            first.text.chars().count()
        } else {
            previous_body_chars.saturating_add(appended_chars)
        }),
    });
    Some(AgentStreamingCacheUpdate {
        turn_id,
        row_id,
        previous_body_len,
        body_len,
        output_char_delta,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum AgentAnswerAction {
    Copy,
    ScrollToUserMessage,
    Fork,
    Timestamp,
}

pub(in crate::app) const AGENT_ANSWER_ACTION_ORDER: [AgentAnswerAction; 4] = [
    AgentAnswerAction::Copy,
    AgentAnswerAction::ScrollToUserMessage,
    AgentAnswerAction::Fork,
    AgentAnswerAction::Timestamp,
];

/// The turn facts a user message row reads.
///
/// The edit affordance and the context menu answer from the same facts;
/// threading them one by one made the renderer take more arguments than its
/// meaning. A reaction is not one of these facts: it comes from the Agent's own
/// notice and belongs to the message, not to the turn.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::app) struct UserMessageTurnState {
    /// The conversation's latest turn; only its message can be edited.
    pub(in crate::app) latest: bool,
    /// The turn has settled.
    pub(in crate::app) complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum UserMessageEditActionState {
    Hidden,
    Disabled,
    Enabled,
}

#[derive(Clone)]
pub(in crate::app) struct UserMessageMenuContext {
    pub(in crate::app) row: TimelineRow,
    pub(in crate::app) row_id: String,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) turn_id: Option<String>,
    pub(in crate::app) first_sequence: i64,
    pub(in crate::app) last_sequence: i64,
    pub(in crate::app) authoritative_end_sequence: i64,
    pub(in crate::app) latest_user_message: bool,
    pub(in crate::app) turn_complete: bool,
    pub(in crate::app) edit_action_state: UserMessageEditActionState,
    pub(in crate::app) row_is_live_view: bool,
    pub(in crate::app) child_session: Option<String>,
    pub(in crate::app) has_attachments: bool,
    pub(in crate::app) mentions: Vec<VibexUseMention>,
    pub(in crate::app) timestamp: Option<i64>,
    pub(in crate::app) foldable: bool,
}

#[derive(Clone)]
pub(in crate::app) struct AgentMessageMenuContext {
    pub(in crate::app) row: TimelineRow,
    pub(in crate::app) row_id: String,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) turn_id: Option<String>,
    pub(in crate::app) last_sequence: i64,
    pub(in crate::app) streaming: bool,
    pub(in crate::app) foldable: bool,
    pub(in crate::app) row_is_live_view: bool,
    pub(in crate::app) child_session: Option<String>,
    pub(in crate::app) timestamp: Option<i64>,
}

#[derive(Clone)]
pub(in crate::app) struct TurnMenuContext {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) fork_sequence: i64,
    pub(in crate::app) process_collapsible: bool,
    pub(in crate::app) process_expanded: bool,
    pub(in crate::app) row_is_live_view: bool,
    pub(in crate::app) fork_disabled: bool,
}

#[derive(Clone)]
pub(in crate::app) struct SelectionMenuContext {
    pub(in crate::app) text: String,
    pub(in crate::app) markdown: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ActivityCopyMode {
    Primary,
    Input,
    Output,
    Details,
    Diff,
    Path,
}

#[derive(Clone)]
pub(in crate::app) struct InlineUserMessageEdit {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) row_id: String,
    pub(in crate::app) source_session_id: VibexSessionId,
    pub(in crate::app) user_sequence: i64,
    pub(in crate::app) expected_source_end_sequence: i64,
    pub(in crate::app) attachments: Vec<InlineComposerAttachment>,
    pub(in crate::app) geometry: ComposerGeometry,
}

impl InlineUserMessageEdit {
    pub(in crate::app) fn matches(
        &self,
        row_id: &str,
        session_id: Option<&VibexSessionId>,
    ) -> bool {
        self.row_id == row_id && session_id == Some(&self.source_session_id)
    }
}

#[derive(Clone)]
pub(in crate::app) struct PendingUserMessageEdit {
    pub(in crate::app) source_session_id: VibexSessionId,
    pub(in crate::app) user_sequence: i64,
    pub(in crate::app) replaced_item_id: Option<TimelineItemId>,
    pub(in crate::app) submitted_at_ms: i64,
    pub(in crate::app) text: String,
    pub(in crate::app) attachments: Vec<MessageAttachment>,
    pub(in crate::app) mentions: Vec<VibexUseMention>,
}

impl PendingUserMessageEdit {
    pub(in crate::app) fn cache_key(&self) -> (VibexSessionId, i64, i64) {
        (
            self.source_session_id.clone(),
            self.user_sequence,
            self.submitted_at_ms,
        )
    }

    pub(in crate::app) fn is_superseded_by(&self, timeline: &TimelineModel) -> bool {
        if timeline.session_id.as_ref() != Some(&self.source_session_id) {
            return false;
        }
        let Some(replaced_item_id) = self.replaced_item_id.as_ref() else {
            return false;
        };
        timeline.items.iter().any(|item| {
            item.sequence == self.user_sequence
                && matches!(&item.payload, TimelinePayload::UserMessage(_))
                && item.id != *replaced_item_id
        })
    }

    pub(in crate::app) fn projected_items(
        &self,
        timeline: &TimelineModel,
    ) -> Option<Vec<TimelineItem>> {
        if timeline.session_id.as_ref() != Some(&self.source_session_id)
            || self.is_superseded_by(timeline)
        {
            return None;
        }
        let mut items = timeline.items.clone();
        let user_item_index = items.iter().position(|item| {
            item.sequence == self.user_sequence
                && matches!(&item.payload, TimelinePayload::UserMessage(_))
        })?;
        let user_item = items.get_mut(user_item_index)?;
        let TimelinePayload::UserMessage(message) = &mut user_item.payload else {
            return None;
        };
        message.text.clone_from(&self.text);
        message.attachments.clone_from(&self.attachments);
        message.mentions.clone_from(&self.mentions);
        user_item.timestamp_ms = self.submitted_at_ms;
        items.truncate(user_item_index + 1);
        Some(items)
    }
}

/// Presentation-only user message retained until the authoritative timeline
/// receives the durable row. The backend remains the source of truth.
#[derive(Clone)]
pub(in crate::app) struct OptimisticUserMessage {
    pub(in crate::app) session_id: VibexSessionId,
    /// The durable submission this row speaks for, when the send minted one.
    ///
    /// A row outlives its send in exactly one case: the runtime refused the
    /// message, so no authoritative row will ever replace it and the text
    /// exists nowhere else. That row is retried, discarded and recovered *by
    /// this key*, so a later send in the same session cannot speak for it.
    /// `None` covers the projections that are not a durable submission at all —
    /// native steering injects into a live turn and mints no submission record.
    pub(in crate::app) message_idempotency_key: Option<String>,
    pub(in crate::app) item_id: TimelineItemId,
    pub(in crate::app) after_sequence: i64,
    pub(in crate::app) submitted_at_ms: i64,
    pub(in crate::app) text: String,
    pub(in crate::app) attachments: Vec<MessageAttachment>,
    pub(in crate::app) mentions: Vec<VibexUseMention>,
    pub(in crate::app) provenance: vibex_core::MessageProvenance,
}

impl OptimisticUserMessage {
    pub(in crate::app) fn cache_key(&self) -> (VibexSessionId, String, i64) {
        (
            self.session_id.clone(),
            self.item_id.as_str().to_string(),
            self.submitted_at_ms,
        )
    }

    /// The row this message projects at `sequence`.
    pub(in crate::app) fn projected_item(&self, sequence: i64) -> TimelineItem {
        let payload = TimelinePayload::UserMessage(UserMessagePayload {
            text: self.text.clone(),
            attachments: self.attachments.clone(),
            mentions: self.mentions.clone(),
            provenance: self.provenance.clone(),
            ..Default::default()
        });
        TimelineItem {
            id: self.item_id.clone(),
            session_id: self.session_id.clone(),
            sequence,
            timestamp_ms: self.submitted_at_ms,
            source: TimelineSource::User,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        }
    }

    /// The same projection for this one row, for the tests that pin the
    /// authoritative-row match.
    #[cfg(test)]
    pub(in crate::app) fn projected_items(
        &self,
        timeline: &TimelineModel,
    ) -> Option<Vec<TimelineItem>> {
        let rows = BTreeMap::from([(self.session_id.as_str().to_string(), vec![self.clone()])]);
        timeline_with_optimistic_user_messages(timeline, &rows, Some(&self.session_id))
    }
}

pub(in crate::app) fn normalized_attachment_mime(mime: Option<&str>) -> Option<String> {
    mime.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase)
}

pub(in crate::app) fn attachment_uri_is_inlinable_local_image(
    attachment: &MessageAttachment,
) -> bool {
    let Some(uri) = attachment.uri.as_deref().map(str::trim) else {
        return false;
    };
    if uri.is_empty()
        || uri.starts_with("data:")
        || uri.starts_with("http://")
        || uri.starts_with("https://")
        || uri.starts_with(vibex_core::UI_SURFACE_QUOTE_URI_PREFIX)
        || uri.starts_with(vibex_core::INLINE_ATTACHMENT_URI_PREFIX)
    {
        return false;
    }
    let path_str = if let Some(stripped) = uri.strip_prefix("file://") {
        stripped
    } else if std::path::Path::new(uri).is_absolute() {
        uri
    } else {
        return false;
    };
    if attachment
        .mime_type
        .as_deref()
        .map(str::trim)
        .is_some_and(|mime| mime.to_ascii_lowercase().starts_with("image/"))
    {
        return true;
    }
    let path_without_query = path_str.split(['?', '#']).next().unwrap_or(path_str);
    std::path::Path::new(path_without_query)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "svg"
            )
        })
}

pub(in crate::app) fn clipboard_image_filename(uri: &str) -> Option<&str> {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("data:")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return None;
    }
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let filename = without_query.rsplit(['/', '\\']).next()?;
    filename.starts_with("clipboard-image-").then_some(filename)
}

/// Whether a local/optimistic attachment and an authoritative remote attachment
/// describe the same attachment after `inline_local_image_attachments` (`file://`
/// or local path -> `data:image/...`), host-side materialization into
/// `<host_home>/clipboard-attachments/clipboard-image-<sha>.<ext>`, and/or
/// `TimelineItem::into_remote_summary` (`data:...` -> `vibex-inline-attachment://{index}`).
pub(in crate::app) fn attachment_matches_remote_authoritative(
    index: usize,
    local: &MessageAttachment,
    remote: &MessageAttachment,
) -> bool {
    if local == remote {
        return true;
    }
    if local.label != remote.label || local.inline_text_offset != remote.inline_text_offset {
        return false;
    }
    let local_mime = normalized_attachment_mime(local.mime_type.as_deref());
    let remote_mime = normalized_attachment_mime(remote.mime_type.as_deref());
    let mime_compatible = local_mime == remote_mime
        || (local_mime.is_none()
            && remote_mime
                .as_deref()
                .is_some_and(|mime| mime.starts_with("image/")))
        || (remote_mime.is_none()
            && local_mime
                .as_deref()
                .is_some_and(|mime| mime.starts_with("image/")));
    if !mime_compatible {
        return false;
    }
    let local_uri = local.uri.as_deref().map(str::trim);
    let remote_uri = remote.uri.as_deref().map(str::trim);
    if local_uri == remote_uri {
        return true;
    }
    let local_is_data = local_uri.is_some_and(|uri| uri.starts_with("data:"));
    let remote_is_data = remote_uri.is_some_and(|uri| uri.starts_with("data:"));
    let local_is_inline_marker =
        local_uri.and_then(vibex_core::inline_attachment_index) == Some(index);
    let remote_is_inline_marker =
        remote_uri.and_then(vibex_core::inline_attachment_index) == Some(index);
    let local_is_inlinable_image = attachment_uri_is_inlinable_local_image(local);
    let remote_is_inlinable_image = attachment_uri_is_inlinable_local_image(remote);

    let materialized_clipboard_pair = if local_is_inlinable_image && remote_is_inlinable_image {
        match (
            local_uri.and_then(clipboard_image_filename),
            remote_uri.and_then(clipboard_image_filename),
        ) {
            (Some(local_name), Some(remote_name)) => local_name == remote_name,
            (None, Some(_)) | (Some(_), None) => true,
            (None, None) => false,
        }
    } else {
        false
    };

    materialized_clipboard_pair
        || (local_is_inlinable_image && (remote_is_data || remote_is_inline_marker))
        || (local_is_data && remote_is_inline_marker)
        || (remote_is_inlinable_image && (local_is_data || local_is_inline_marker))
        || (remote_is_data && local_is_inline_marker)
}

pub(in crate::app) fn attachments_match_remote_authoritative(
    local: &[MessageAttachment],
    remote: &[MessageAttachment],
) -> bool {
    local.len() == remote.len()
        && local
            .iter()
            .zip(remote.iter())
            .enumerate()
            .all(|(index, (local, remote))| {
                attachment_matches_remote_authoritative(index, local, remote)
            })
}

/// Merges authoritative remote queued attachments with the client's existing
/// attachments for the same queued entry.
///
/// When the remote host materialized an image into its own home directory
/// (`file:///home/remote/.../clipboard-image-<sha>.png`) or echoed an inline
/// `data:` URI, keep the originating client's matching local file path when it
/// is still readable on this machine so previewing, editing, and optimistic
/// dispatch continue to work locally without discarding remote edits when an
/// attachment actually changes.
pub(in crate::app) fn merge_remote_queued_attachments(
    local: &[MessageAttachment],
    remote: &[MessageAttachment],
) -> Vec<MessageAttachment> {
    remote
        .iter()
        .enumerate()
        .map(|(index, remote_att)| {
            let Some(local_att) = local.get(index) else {
                return remote_att.clone();
            };
            if !attachment_matches_remote_authoritative(index, local_att, remote_att) {
                return remote_att.clone();
            }
            let local_readable = local_att
                .uri
                .as_deref()
                .and_then(attachment_local_path)
                .is_some_and(|path| Path::new(&path).is_file());
            let remote_readable_locally = remote_att
                .uri
                .as_deref()
                .and_then(attachment_local_path)
                .is_some_and(|path| Path::new(&path).is_file());
            if local_readable && !remote_readable_locally {
                local_att.clone()
            } else {
                remote_att.clone()
            }
        })
        .collect()
}

/// The unsent rows `timeline` has already recorded, one authoritative row per
/// unsent one.
///
/// A text match alone would retire two different sends of the same words when
/// only the first had been delivered; pairing them consumes each authoritative
/// row once, so the second send keeps standing until its own row lands.
pub(in crate::app) fn confirmed_optimistic_rows(
    rows: &[&OptimisticUserMessage],
    timeline: &TimelineModel,
) -> BTreeSet<usize> {
    let mut confirmed = BTreeSet::new();
    if rows
        .first()
        .is_none_or(|row| timeline.session_id.as_ref() != Some(&row.session_id))
    {
        return confirmed;
    }
    for item in &timeline.items {
        let TimelinePayload::UserMessage(message) = &item.payload else {
            continue;
        };
        let Some(index) = rows.iter().enumerate().position(|(index, row)| {
            !confirmed.contains(&index)
                && item.sequence > row.after_sequence
                && message.text.trim() == row.text.trim()
                && attachments_match_remote_authoritative(&row.attachments, &message.attachments)
        }) else {
            continue;
        };
        confirmed.insert(index);
    }
    confirmed
}

/// The rows `timeline` has not answered yet, oldest first.
pub(in crate::app) fn unconfirmed_optimistic_rows<'a>(
    rows: &'a [OptimisticUserMessage],
    timeline: &TimelineModel,
) -> Vec<&'a OptimisticUserMessage> {
    let refs = rows.iter().collect::<Vec<_>>();
    let confirmed = confirmed_optimistic_rows(&refs, timeline);
    refs.into_iter()
        .enumerate()
        .filter(|(index, _)| !confirmed.contains(index))
        .map(|(_, row)| row)
        .collect()
}

/// Every unsent row a live view may project ahead of the authority, oldest
/// first.
///
/// The store keeps several rows per session on purpose: a refused send leaves a
/// message the authority never recorded, and the reader's next send must not
/// overwrite it. They are appended in submission order so the projection reads
/// the way the reader typed, and every later row sorts after the ones already on
/// screen.
pub(in crate::app) fn optimistic_user_messages_for_view<'a>(
    timeline: &TimelineModel,
    messages: &'a BTreeMap<String, Vec<OptimisticUserMessage>>,
    view_session_id: Option<&VibexSessionId>,
) -> Vec<&'a OptimisticUserMessage> {
    let Some(session_id) = timeline.session_id.as_ref().or(view_session_id) else {
        return Vec::new();
    };
    messages
        .get(session_id.as_str())
        .map(|rows| rows.iter().collect())
        .unwrap_or_default()
}

/// The rows of `timeline` with every unsent message projected after them.
///
/// `None` when nothing is left to project, so a caller can fall back to the
/// authoritative projection without rebuilding it.
pub(in crate::app) fn timeline_with_optimistic_user_messages(
    timeline: &TimelineModel,
    messages: &BTreeMap<String, Vec<OptimisticUserMessage>>,
    view_session_id: Option<&VibexSessionId>,
) -> Option<Vec<TimelineItem>> {
    let session_id = timeline.session_id.as_ref().or(view_session_id)?;
    if timeline
        .session_id
        .as_ref()
        .is_some_and(|bound| bound != session_id)
    {
        return None;
    }
    let refs = optimistic_user_messages_for_view(timeline, messages, Some(session_id));
    let rows = refs.iter().map(|row| (*row).clone()).collect::<Vec<_>>();
    let pending = unconfirmed_optimistic_rows(&rows, timeline);
    let mut items = timeline.items.clone();
    for message in &pending {
        let sequence = items
            .last()
            .map(|item| item.sequence.saturating_add(1))
            .unwrap_or(1);
        items.push(message.projected_item(sequence));
    }
    (!pending.is_empty()).then_some(items)
}

pub(in crate::app) fn agent_answer_actions(
    has_timestamp: bool,
) -> impl Iterator<Item = AgentAnswerAction> {
    AGENT_ANSWER_ACTION_ORDER
        .into_iter()
        .filter(move |action| has_timestamp || !matches!(action, AgentAnswerAction::Timestamp))
}

pub(in crate::app) fn user_message_edit_action_state(
    latest_user_message: bool,
    turn_complete: bool,
    needs_authoritative_refetch: bool,
    session_state: Option<AgentSessionState>,
    action_pending: bool,
) -> UserMessageEditActionState {
    if !latest_user_message {
        return UserMessageEditActionState::Hidden;
    }
    if turn_complete
        && !needs_authoritative_refetch
        && !action_pending
        && matches!(
            session_state,
            Some(AgentSessionState::Idle | AgentSessionState::Error)
        )
    {
        UserMessageEditActionState::Enabled
    } else {
        UserMessageEditActionState::Disabled
    }
}

/// How far the viewport's bottom is above the content's bottom.
///
/// `offset_y` is where the viewport starts (zero at the top, negative as it
/// moves down) and `max_offset_y` is how far it can travel, as a positive
/// distance. At the bottom edge the two cancel to zero.
/// A single height to seed an unmeasured row with.
///
/// `ListState` gives every row it has not measured the same hint, so the
/// document it reports is `rows * hint`, and the seed's job is to make that
/// product match the row table. That makes the *mean* the right number: it is
/// the one value whose product with the row count is the table's own total.
///
/// The median reads as the more typical row, but a document seeded with it is
/// shorter than the real one as soon as long and short rows are mixed — and a
/// transcript is nothing but mixed. Every reseed (a new turn, a width change, a
/// lost hint) then resolves the reader's place against that shorter document,
/// which is why a turn arriving while the reader is on the live edge threw the
/// viewport hundreds of pixels up the conversation: nineteen rows seeded at
/// their median left the bottom that far short of where it really is.
pub(in crate::app) fn timeline_row_height_hint(rows: &[Size<Pixels>]) -> Option<Pixels> {
    let mut total = px(0.0);
    let mut measured = 0usize;
    for row in rows {
        if row.height > px(0.0) {
            total += row.height;
            measured += 1;
        }
    }
    (measured > 0).then(|| total / measured as f32)
}

pub(in crate::app) fn timeline_distance_to_bottom(offset_y: f32, max_offset_y: f32) -> f32 {
    (max_offset_y + offset_y).max(0.0)
}

/// Distance above `logical_top` estimated from the row-size table.
///
/// Prepending an older page uses `ListState::splice(0..0, added)`, which leaves
/// the spliced rows unmeasured (`0px` in the list's own SumTree) until the
/// reader actually scrolls into them. Reading only the list's SumTree offset
/// therefore reports `distance_to_top == 0` after every prepend and cascades
/// older-page fetches all the way to sequence 1.
pub(in crate::app) fn timeline_table_distance_to_top(
    row_sizes: &[Size<Pixels>],
    list_item_count: usize,
    logical_top: gpui::ListOffset,
) -> f32 {
    if list_item_count == 0 || row_sizes.len() != list_item_count {
        return 0.0;
    }
    let rows_above = logical_top.item_ix.min(row_sizes.len());
    let above_height: f32 = row_sizes[..rows_above]
        .iter()
        .map(|size| f32::from(size.height).max(0.0))
        .sum();
    (above_height + f32::from(logical_top.offset_in_item).max(0.0)).max(0.0)
}

/// Whether the row-size table already fills more than one viewport.
///
/// Mirrors [`timeline_table_distance_to_top`]: after `splice(0..0, added)`
/// prepends unmeasured rows, `ListState::max_offset_for_scrollbar()` excludes
/// their height until they are laid out, which otherwise leaves `scrollable`
/// false and keeps auto-loading older pages even when the transcript already
/// spans multiple screens.
pub(in crate::app) fn timeline_table_is_scrollable(
    row_sizes: &[Size<Pixels>],
    list_item_count: usize,
    viewport_height: f32,
) -> bool {
    if viewport_height <= 0.0 || list_item_count == 0 || row_sizes.len() != list_item_count {
        return false;
    }
    let total_height: f32 = row_sizes
        .iter()
        .map(|size| f32::from(size.height).max(0.0))
        .sum();
    total_height > viewport_height
}

/// What the viewport says about prefetching older history.
#[derive(Clone, Copy)]
pub(in crate::app) struct TimelineOlderPrefetch {
    pub(in crate::app) distance_to_top: f32,
    pub(in crate::app) viewport_height: f32,
    pub(in crate::app) has_older: bool,
    pub(in crate::app) in_flight: usize,
    pub(in crate::app) following_bottom: bool,
    pub(in crate::app) scrollable: bool,
    pub(in crate::app) loading: bool,
}

/// Whether the reader is close enough to the top to start the next page.
///
/// The trigger is deliberately not the literal top: a page takes a round trip,
/// so waiting for it would show an empty band. It is also deliberately not
/// "whenever there is history below": a reader parked at the bottom of a
/// scrollable transcript has no use for pages they will never scroll to.
///
/// A transcript that does not fill its viewport is the exception. There is no
/// scroll for the reader to make, so the window has to extend itself until
/// there is a screenful to read or the history runs out — otherwise opening a
/// turn whose rows the projection folds into a handful leaves the reader with
/// that handful and no way to ask for the rest.
pub(in crate::app) fn timeline_should_prefetch_older(state: TimelineOlderPrefetch) -> bool {
    !state.loading
        && state.has_older
        && (!state.following_bottom || !state.scrollable)
        && state.in_flight < AGENT_TIMELINE_OLDER_MAX_IN_FLIGHT
        && state.viewport_height > 0.0
        && state.distance_to_top <= state.viewport_height * AGENT_TIMELINE_OLDER_PREFETCH_SCREENS
}

pub(in crate::app) fn timeline_should_resume_follow_after_scroll_idle(
    scrolled_toward_bottom: bool,
    distance_to_bottom: f32,
    scrollbar_interaction_active: bool,
) -> bool {
    scrolled_toward_bottom
        && !scrollbar_interaction_active
        && distance_to_bottom <= AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX
}

pub(in crate::app) fn timeline_should_show_bottom_control(
    scrollable: bool,
    following_bottom: bool,
    distance_to_bottom: f32,
    currently_visible: bool,
) -> bool {
    scrollable
        && !following_bottom
        && distance_to_bottom > AGENT_TIMELINE_NEAR_BOTTOM_THRESHOLD_PX
        && (currently_visible
            || distance_to_bottom >= AGENT_TIMELINE_BOTTOM_CONTROL_REVEAL_THRESHOLD_PX)
}

pub(in crate::app) fn timeline_should_auto_follow_content(
    following_bottom: bool,
    scroll_wheel_active: bool,
    scrollbar_interaction_active: bool,
    content_extent_changed: bool,
) -> bool {
    following_bottom
        && !scroll_wheel_active
        && !scrollbar_interaction_active
        && content_extent_changed
}

/// Locate the virtual timeline row under the viewport top for a scroll offset.
///
/// `offset_y` is the raw [`ScrollHandle`] offset (zero at the top, negative
/// while scrolled down) and `padding_top` is the list's own top padding, which
/// scrolls with the content. The returned offset is how far the viewport top
/// sits below the row's top, so it is negative while the list is parked above
/// the first row. Capturing this anchor lets a session switch or an
/// authoritative replacement put the same conversation content back under the
/// viewport after the virtual row extents changed.
#[cfg(test)]
pub(in crate::app) fn timeline_scroll_anchor_from_offset(
    row_heights: &[f32],
    offset_y: f32,
    padding_top: f32,
) -> Option<(usize, f32)> {
    let viewport_top = -offset_y - padding_top;
    let mut row_top = 0.0;
    for (index, height) in row_heights.iter().enumerate() {
        if row_top + height > viewport_top {
            return Some((index, viewport_top - row_top));
        }
        row_top += height;
    }
    row_heights
        .len()
        .checked_sub(1)
        .map(|index| (index, row_heights[index]))
}

/// The timeline rows the pane's viewport currently shows.
///
/// `offset_y` is the raw [`ScrollHandle`] offset (zero at the top, negative
/// while scrolled down) and `padding_top` is the list's own top padding, which
/// scrolls with the content — the same pair [`timeline_scroll_anchor_from_offset`]
/// resolves the viewport's top row with. A row counts while any of it is on
/// screen, and the viewport's own height is measured from the scroll handle's
/// bounds, so a viewport that straddles a turn boundary reports both turns.
/// That is what lets the turn preview rail keep every turn the reader can
/// actually see lit at once instead of only the one the pointer names.
pub(in crate::app) fn timeline_visible_row_range(
    row_heights: impl IntoIterator<Item = f32>,
    offset_y: f32,
    padding_top: f32,
    viewport_height: f32,
) -> Range<usize> {
    if !(viewport_height.is_finite() && viewport_height > 0.0) {
        // Before the first layout reports the pane there is no viewport to
        // intersect, and lighting a guessed row would be worse than none.
        return 0..0;
    }
    let viewport_top = -offset_y - padding_top;
    let viewport_bottom = viewport_top + viewport_height;
    let mut visible: Option<Range<usize>> = None;
    let mut row_top = 0.0;
    for (index, height) in row_heights.into_iter().enumerate() {
        let row_bottom = row_top + height;
        if row_bottom > viewport_top && row_top < viewport_bottom {
            match visible.as_mut() {
                Some(visible) => visible.end = index + 1,
                None => visible = Some(index..index + 1),
            }
        }
        row_top = row_bottom;
    }
    visible.unwrap_or(0..0)
}

/// Scroll offset that puts `row_index`'s top `offset_in_row` below the viewport
/// top. The inverse of [`timeline_scroll_anchor_from_offset`], so an unchanged
/// row table maps an offset back to itself.
#[cfg(test)]
pub(in crate::app) fn timeline_scroll_offset_for_anchor(
    row_heights: &[f32],
    row_index: usize,
    offset_in_row: f32,
    padding_top: f32,
) -> Option<f32> {
    if row_index >= row_heights.len() {
        return None;
    }
    let row_top: f32 = row_heights[..row_index].iter().sum();
    Some(-(padding_top + row_top + offset_in_row))
}

/// The sequence range a turn covers, as an anchor identity.
///
/// Every row of the turn carries its own range, so the turn's span is the union
/// of the rows it still holds. A turn whose rows are all empty has no identity
/// to anchor on and reports `None`.
pub(in crate::app) fn timeline_turn_anchor_span(
    turn: &TimelineConversationTurn,
) -> Option<TimelineAnchorSpan> {
    let rows = turn.rows();
    let mut span: Option<TimelineAnchorSpan> = None;
    for row in rows {
        span = Some(match span {
            Some(current) => TimelineAnchorSpan {
                first_sequence: current.first_sequence.min(row.first_sequence),
                last_sequence: current.last_sequence.max(row.last_sequence),
            },
            None => TimelineAnchorSpan {
                first_sequence: row.first_sequence,
                last_sequence: row.last_sequence,
            },
        });
    }
    span
}

pub(in crate::app) fn stable_streaming_timeline_height(
    previous_height: Option<f32>,
    measured_height: f32,
    preserve_streaming_extent: bool,
) -> f32 {
    if preserve_streaming_extent {
        previous_height
            .unwrap_or(measured_height)
            .max(measured_height)
    } else {
        measured_height
    }
}

pub(in crate::app) fn streaming_extent_is_preserved(
    preserve_streaming_extent: bool,
    previous_layout_signature: Option<u64>,
    current_layout_signature: Option<u64>,
) -> bool {
    preserve_streaming_extent
        && current_layout_signature.is_some()
        && previous_layout_signature == current_layout_signature
}

pub(in crate::app) fn stable_streaming_timeline_height_for_layout(
    previous_height: Option<f32>,
    measured_height: f32,
    preserve_streaming_extent: bool,
    previous_layout_signature: Option<u64>,
    current_layout_signature: Option<u64>,
) -> f32 {
    stable_streaming_timeline_height(
        previous_height,
        measured_height,
        streaming_extent_is_preserved(
            preserve_streaming_extent,
            previous_layout_signature,
            current_layout_signature,
        ),
    )
}

pub(in crate::app) fn measured_timeline_layout_signature(
    previous_height: Option<f32>,
    measured_height: f32,
    previous_signature: Option<u64>,
    signature: Option<u64>,
) -> Option<u64> {
    // A windowed process run can still reserve its old extent in the frame
    // that measures a changed disclosure. Keep the shrink guard released until
    // the turn reports the new extent, including after nested measurement.
    if previous_signature.is_none()
        && previous_height.is_some_and(|height| (height - measured_height).abs() < 1.0)
    {
        None
    } else {
        signature
    }
}

/// A repeatable smaller intrinsic measurement observed while the streaming
/// preserve policy still owns a turn's virtual extent.
///
/// The policy holds the previous extent on the first observation because
/// incomplete Markdown can reparse into a shorter document for a frame or two.
/// A candidate that keeps repeating while the turn reshapes nothing, however,
/// is real content reduction - a collapsed card, merged process rows, or
/// activity grouped into one summary line. Holding that back forever is what
/// leaves a blank band under the last row, so a settled candidate replaces the
/// held extent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct StreamingShrinkCandidate {
    pub(in crate::app) height: f32,
    pub(in crate::app) observed_at: Instant,
    pub(in crate::app) confirmations: u8,
}

impl StreamingShrinkCandidate {
    /// Fold one smaller measurement into the candidate. A different height
    /// restarts the window: a still growing document is not settling.
    pub(in crate::app) fn observe(
        previous: Option<Self>,
        measured_height: f32,
        now: Instant,
    ) -> Self {
        match previous.filter(|candidate| {
            (candidate.height - measured_height).abs() < AGENT_TIMELINE_STREAMING_SHRINK_EPSILON_PX
        }) {
            Some(previous) => Self {
                height: measured_height,
                observed_at: previous.observed_at,
                confirmations: previous.confirmations.saturating_add(1),
            },
            None => Self {
                height: measured_height,
                observed_at: now,
                confirmations: 1,
            },
        }
    }

    pub(in crate::app) fn is_settled(&self, now: Instant) -> bool {
        self.confirmations >= AGENT_TIMELINE_STREAMING_SHRINK_CONFIRMATIONS
            && now.saturating_duration_since(self.observed_at)
                >= AGENT_TIMELINE_STREAMING_SHRINK_SETTLE
    }
}

/// Resolve a measurement taken while the preserve policy holds a turn's extent.
///
/// Returns the extent to keep plus the shrink candidate that survives the
/// frame: an unsettled candidate keeps the held extent and stays queued so the
/// next paint can confirm it; a settled one releases the extent to the freshly
/// measured content so bottom-follow can reclaim the freed space.
pub(in crate::app) fn settle_streaming_timeline_shrink(
    previous_height: Option<f32>,
    raw_measured_height: f32,
    stable_height: f32,
    preserve_streaming_extent: bool,
    candidate: Option<StreamingShrinkCandidate>,
    now: Instant,
) -> (f32, Option<StreamingShrinkCandidate>) {
    let is_shrinking = preserve_streaming_extent
        && previous_height.is_some_and(|previous| {
            raw_measured_height < previous - AGENT_TIMELINE_STREAMING_SHRINK_EPSILON_PX
        });
    if !is_shrinking {
        return (stable_height, None);
    }

    let candidate = StreamingShrinkCandidate::observe(candidate, raw_measured_height, now);
    if candidate.is_settled(now) {
        (raw_measured_height, None)
    } else {
        (stable_height, Some(candidate))
    }
}

pub(in crate::app) fn timeline_layout_width_changed(
    previous: Option<f32>,
    current: Option<f32>,
) -> bool {
    match (previous, current) {
        (Some(previous), Some(current)) => {
            (previous - current).abs() >= AGENT_TIMELINE_LAYOUT_WIDTH_EPSILON_PX
        }
        _ => true,
    }
}

pub(in crate::app) fn timeline_turn_duration_end(
    turn_complete: bool,
    ended_at_ms: Option<i64>,
) -> Option<i64> {
    turn_complete.then_some(ended_at_ms).flatten()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum AgentGenerationPhase {
    Preparing,
    Thinking,
    CallingTool,
    Generating,
    WaitingForApproval,
}

#[derive(Debug)]
pub(in crate::app) struct AgentGenerationStats {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) started_at_ms: i64,
    pub(in crate::app) output_token_baseline: Option<u64>,
    pub(in crate::app) estimated_output_chars: Option<usize>,
    pub(in crate::app) compaction_count: Option<usize>,
    pub(in crate::app) last_generated_tokens: Option<u64>,
    pub(in crate::app) last_token_sample_at: Instant,
    pub(in crate::app) tokens_per_second: Option<f32>,
}

impl AgentGenerationStats {
    pub(in crate::app) fn new(
        turn_id: String,
        started_at_ms: i64,
        output_token_baseline: Option<u64>,
        compaction_count: usize,
    ) -> Self {
        Self {
            turn_id,
            started_at_ms,
            output_token_baseline,
            estimated_output_chars: None,
            compaction_count: Some(compaction_count),
            last_generated_tokens: None,
            last_token_sample_at: Instant::now(),
            tokens_per_second: None,
        }
    }
}

pub(in crate::app) fn agent_generation_phase(
    turn: &TimelineConversationTurn,
) -> AgentGenerationPhase {
    if turn.pending_permission {
        return AgentGenerationPhase::WaitingForApproval;
    }

    let latest_streaming_row = turn
        .conclusion_row
        .iter()
        .chain(turn.process_rows.iter().rev())
        .find(|row| row.streaming);
    match latest_streaming_row.map(|row| row.kind) {
        Some(TimelineRowKind::AgentMessage) => AgentGenerationPhase::Generating,
        Some(
            TimelineRowKind::ToolCall
            | TimelineRowKind::Command
            | TimelineRowKind::FileOperation
            | TimelineRowKind::WebSearch
            | TimelineRowKind::Collaboration
            | TimelineRowKind::ImageGeneration,
        ) => AgentGenerationPhase::CallingTool,
        Some(TimelineRowKind::Reasoning) => AgentGenerationPhase::Thinking,
        Some(_) | None if turn.live_status.is_some() => AgentGenerationPhase::Thinking,
        Some(_) | None => AgentGenerationPhase::Preparing,
    }
}

/// The plain word a running turn's phase reads as.
///
/// This is the fixed vocabulary. The information bar above the composer draws
/// these words as they stand — `准备中`, `思考中`, `调用工具`, `生成中` — and
/// the timeline's pending row closes them with the single ellipsis that marks
/// work still going. Keeping the mark out of the table is what lets the row
/// wear it exactly once, and it is the whole set of words the bar may state:
/// the runtime's own line is deliberately not one of them.
///
/// The waiting-for-approval arm is a stopped turn rather than an in-progress
/// one, and neither surface renders it: an unanswered request is answered from
/// `agent_waiting_confirmation` first, by the bar and by the row.
pub(in crate::app) fn agent_generation_phase_label(
    phase: AgentGenerationPhase,
    locale: locale::ResolvedLocale,
) -> &'static str {
    match (phase, locale) {
        (AgentGenerationPhase::Preparing, locale::ResolvedLocale::En) => "Preparing",
        (AgentGenerationPhase::Preparing, locale::ResolvedLocale::ZhCn) => "准备中",
        (AgentGenerationPhase::Preparing, locale::ResolvedLocale::ZhTw) => "準備中",
        (AgentGenerationPhase::Thinking, locale::ResolvedLocale::En) => "Thinking",
        (AgentGenerationPhase::Thinking, locale::ResolvedLocale::ZhCn) => "思考中",
        (AgentGenerationPhase::Thinking, locale::ResolvedLocale::ZhTw) => "思考中",
        (AgentGenerationPhase::CallingTool, locale::ResolvedLocale::En) => "Calling tool",
        (AgentGenerationPhase::CallingTool, locale::ResolvedLocale::ZhCn) => "调用工具",
        (AgentGenerationPhase::CallingTool, locale::ResolvedLocale::ZhTw) => "呼叫工具",
        (AgentGenerationPhase::Generating, locale::ResolvedLocale::En) => "Generating",
        (AgentGenerationPhase::Generating, locale::ResolvedLocale::ZhCn) => "生成中",
        (AgentGenerationPhase::Generating, locale::ResolvedLocale::ZhTw) => "生成中",
        (AgentGenerationPhase::WaitingForApproval, locale::ResolvedLocale::En) => {
            "Waiting for approval"
        }
        (AgentGenerationPhase::WaitingForApproval, locale::ResolvedLocale::ZhCn) => "等待确认",
        (AgentGenerationPhase::WaitingForApproval, locale::ResolvedLocale::ZhTw) => "等待確認",
        // The added languages read the English phase name; the sentence is in
        // the catalogue under exactly that text, so a translated phase label
        // can be wired in without touching this match again.
        (phase, _) => match phase {
            AgentGenerationPhase::Preparing => "Preparing",
            AgentGenerationPhase::Thinking => "Thinking",
            AgentGenerationPhase::CallingTool => "Calling tool",
            AgentGenerationPhase::Generating => "Generating",
            AgentGenerationPhase::WaitingForApproval => "Waiting for approval",
        },
    }
}

/// The words a running turn does its work in, as the timeline's pending row
/// draws them.
///
/// The runtime's own line when it has written one, the turn's phase otherwise.
/// The row is the surface that says work is still arriving, so it closes this
/// unbounded wording with the one ellipsis its pending indicator wears
/// ([`agent_progress_label`]).
///
/// The information bar above the composer deliberately does not read this
/// projection. The runtime's line streams the model's own words while it
/// thinks, and a bar that echoed them would draw a half-written sentence of
/// reasoning where the reader expects the turn's phase; it states the fixed
/// vocabulary alone ([`agent_generation_status_label`]).
pub(in crate::app) fn agent_live_progress_text(
    turn: &TimelineConversationTurn,
    locale: locale::ResolvedLocale,
) -> String {
    if turn.pending_permission {
        // Waiting on the reader replaces the phase: nothing is progressing
        // until the request is answered.
        return locale::strings(locale)
            .agent_waiting_confirmation
            .to_string();
    }
    match turn.live_status.as_deref().map(str::trim) {
        Some(activity) if !activity.is_empty() => activity.to_string(),
        _ => agent_generation_phase_label(agent_generation_phase(turn), locale).to_string(),
    }
}

/// The fixed word the information bar above the composer states for `turn`.
///
/// The bar is the phase surface, not the activity surface: it names one of the
/// words in [`agent_generation_phase_label`] and never the runtime's own line.
/// That line carries the model's half-written words while it thinks, and a cut
/// sentence of its reasoning belongs to the timeline's pending row
/// ([`agent_live_progress_text`]) — the two surfaces read differently on
/// purpose, so the bar is never mistaken for the row's loading text.
///
/// Waiting on the reader is the one phrase that is not a phase word: the turn
/// has stopped, and nothing progresses until the request is answered. The bar
/// states it plainly, without the mark the row wears.
pub(in crate::app) fn agent_generation_status_label(
    turn: &TimelineConversationTurn,
    locale: locale::ResolvedLocale,
) -> String {
    if turn.pending_permission {
        return locale::strings(locale)
            .agent_waiting_confirmation
            .trim_end_matches(['.', '…'])
            .trim_end()
            .to_string();
    }
    agent_generation_phase_label(agent_generation_phase(turn), locale).to_string()
}

/// How many subagent cards keep their facts cached before the cache starts
/// over.
pub(in crate::app) const CLAUDE_SUBAGENT_CARD_FACTS_CACHE_LIMIT: usize = 256;

/// The [`VibexWorkbench::timeline_command_expansion`] key of a subagent card.
pub(in crate::app) fn timeline_subagent_card_key(subagent_ref: &str) -> String {
    format!("subagent-card:{subagent_ref}")
}

/// The words the information bar states for what a running turn waits on.
pub(in crate::app) fn turn_wait_reason_text(reason: &TurnWaitReason) -> String {
    match reason {
        TurnWaitReason::Approval { title } => title.clone(),
        TurnWaitReason::Retry { title, detail } => {
            let detail = detail.lines().next().unwrap_or_default().trim();
            if detail.is_empty() {
                title.clone()
            } else {
                format!("{title} · {detail}")
            }
        }
        TurnWaitReason::Subagents { count: 1, latest } => locale::text_filled(
            "Waiting on subagent: {name}",
            "等待子代理：{name}",
            "等待子代理：{name}",
            &[("name", latest.clone())],
        ),
        TurnWaitReason::Subagents { count, latest } => locale::text_filled(
            "Waiting on {count} subagents · {name}",
            "等待 {count} 个子代理 · {name}",
            "等待 {count} 個子代理 · {name}",
            &[("count", count.to_string()), ("name", latest.clone())],
        ),
        TurnWaitReason::BackgroundTasks { count: 1, latest } => locale::text_filled(
            "Waiting on background work: {name}",
            "等待后台工作：{name}",
            "等待背景工作：{name}",
            &[("name", latest.clone())],
        ),
        TurnWaitReason::BackgroundTasks { count, latest } => locale::text_filled(
            "Waiting on {count} background tasks · {name}",
            "等待 {count} 个后台任务 · {name}",
            "等待 {count} 個背景任務 · {name}",
            &[("count", count.to_string()), ("name", latest.clone())],
        ),
        TurnWaitReason::Tool { title } => title.clone(),
    }
}

pub(in crate::app) fn agent_generation_tool_call_count(turn: &TimelineConversationTurn) -> usize {
    turn.process_rows
        .iter()
        .filter(|row| {
            matches!(
                row.kind,
                TimelineRowKind::ToolCall
                    | TimelineRowKind::Command
                    | TimelineRowKind::FileOperation
                    | TimelineRowKind::WebSearch
                    | TimelineRowKind::Collaboration
                    | TimelineRowKind::ImageGeneration
            )
        })
        .count()
}

pub(in crate::app) fn agent_generation_compaction_count(
    turn: &TimelineConversationTurn,
    timeline_items: &[TimelineItem],
) -> usize {
    let Some((start_sequence, projected_end_sequence)) = timeline_turn_sequence_range(turn) else {
        return 0;
    };
    let end_sequence = if timeline_turn_finished(turn) {
        projected_end_sequence
    } else {
        timeline_items
            .last()
            .map_or(projected_end_sequence, |item| {
                projected_end_sequence.max(item.sequence)
            })
    };
    let start_index = timeline_items.partition_point(|item| item.sequence < start_sequence);
    let end_index = timeline_items.partition_point(|item| item.sequence <= end_sequence);
    timeline_items[start_index..end_index]
        .iter()
        .filter(|item| {
            matches!(
                &item.payload,
                TimelinePayload::SystemNotice(notice) if notice.is_context_compaction()
            )
        })
        .count()
}

pub(in crate::app) fn timeline_turn_file_changes_cache_sequence(
    turn: &TimelineConversationTurn,
) -> i64 {
    // A subagent's file changes are the turn's too, under its card or not.
    turn.rows()
        .filter(|row| row.kind == TimelineRowKind::FileOperation)
        .map(|row| row.last_sequence)
        .max()
        .unwrap_or_default()
}

pub(in crate::app) fn turn_file_changes_line_counts(
    summary: &TurnFileChangesSummary,
) -> Option<(usize, usize)> {
    summary
        .files
        .iter()
        .any(|file| file.has_line_counts)
        .then_some((
            summary.files.iter().map(|file| file.added_lines).sum(),
            summary.files.iter().map(|file| file.removed_lines).sum(),
        ))
}

pub(in crate::app) fn estimated_agent_output_chars(
    turn: &TimelineConversationTurn,
) -> Option<usize> {
    // Reasoning deltas are model output too. In Timeline mode they stream into
    // `process_rows`; in LatestAtBottom mode streaming reasoning rows are
    // filtered out and the text only accumulates in `live_status`. The two
    // sources overlap, so `live_status` is counted only when no reasoning row
    // already carries the stream, otherwise the tail would be double-counted.
    let mut streaming_reasoning_row_present = false;
    let mut output_chars = 0usize;
    for row in turn.process_rows.iter().chain(turn.conclusion_row.iter()) {
        match row.kind {
            TimelineRowKind::AgentMessage => output_chars += row.body.chars().count(),
            TimelineRowKind::Reasoning => {
                streaming_reasoning_row_present |= row.streaming;
                output_chars += row.body.chars().count();
            }
            _ => {}
        }
    }
    if !streaming_reasoning_row_present && let Some(status) = turn.live_status.as_deref() {
        output_chars += status.chars().count();
    }
    (output_chars > 0).then_some(output_chars)
}

#[cfg(test)]
pub(in crate::app) fn estimated_agent_output_tokens(
    turn: &TimelineConversationTurn,
) -> Option<u64> {
    estimated_agent_output_chars(turn)
        .map(|output_chars| (output_chars as u64).saturating_add(3) / 4)
}

#[cfg(test)]
pub(in crate::app) fn agent_generation_output_tokens(
    turn: &TimelineConversationTurn,
    output_tokens: Option<u64>,
    output_token_baseline: Option<u64>,
) -> Option<u64> {
    let reported = match (output_tokens, output_token_baseline) {
        (Some(current), Some(baseline)) => {
            current.checked_sub(baseline).filter(|tokens| *tokens > 0)
        }
        (Some(current), None) if current > 0 => Some(current),
        _ => None,
    };
    reported.or_else(|| estimated_agent_output_tokens(turn))
}

pub(in crate::app) fn agent_generation_token_rate(
    previous_tokens: Option<u64>,
    current_tokens: Option<u64>,
    elapsed: Duration,
) -> Option<f32> {
    let (Some(previous), Some(current)) = (previous_tokens, current_tokens) else {
        return None;
    };
    let elapsed_seconds = elapsed.as_secs_f32();
    // `then`, not `then_some`: the difference is computed in the argument, and
    // `then_some` evaluates its argument either way. A counter that went
    // backwards — a re-read, a compacted context, a different source for the
    // same turn — asks for a smaller-minus-larger subtraction, which the
    // debug overflow check turns into a process abort.
    (current > previous && elapsed_seconds > 0.0)
        .then(|| (current - previous) as f32 / elapsed_seconds)
}

pub(in crate::app) fn timeline_session_state_for_render(
    selected_session_id: Option<&VibexSessionId>,
    timeline_session_id: Option<&VibexSessionId>,
    agent_loading: bool,
    session_state: Option<AgentSessionState>,
) -> Option<AgentSessionState> {
    if agent_loading || selected_session_id != timeline_session_id {
        None
    } else {
        session_state
    }
}

/// Whether the turn is over for display.
///
/// A superseded turn never receives another item — a queued message was
/// steered into it or interrupted it — so it must stop counting time and stop
/// showing the live indicator even though it has no terminal response of its
/// own.
pub(in crate::app) fn timeline_turn_finished(turn: &TimelineConversationTurn) -> bool {
    turn.complete || turn.superseded
}

pub(in crate::app) fn timeline_turn_process_expanded(
    turn: &TimelineConversationTurn,
    explicit_expansion: Option<bool>,
) -> bool {
    // A superseded turn keeps its process visible: the work it already did is
    // the only record of what the queued message replaced.
    explicit_expansion.unwrap_or(
        timeline_turn_conclusion_row(turn).is_none() && (!turn.complete || turn.superseded),
    )
}

pub(in crate::app) fn timeline_turn_conclusion_row(
    turn: &TimelineConversationTurn,
) -> Option<&TimelineRow> {
    turn.conclusion_row
        .as_ref()
        .filter(|row| !row.body.trim().is_empty())
}

/// Renders the smooth ease-out translucent gradient veil pinned to the top
/// edge of a project session's timeline viewport.
///
/// Uses non-interactive, abutting two-stop GPUI `linear_gradient` bands so
/// pointer, wheel, text-selection, and context-menu events pass straight
/// through to the underlying list, while wallpaper-faded backgrounds scale
/// proportionally via `Hsla::opacity` without double-compounding alpha.
pub(in crate::app) fn render_timeline_top_fade_veil(background: Hsla) -> AnyElement {
    let mut veil = v_flex()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .overflow_hidden();
    for (height_px, from_alpha, to_alpha) in AGENT_TIMELINE_TOP_FADE_BANDS {
        veil = veil.child(
            div()
                .w_full()
                .h(px(height_px))
                .flex_none()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(background.opacity(from_alpha), 0.0),
                    linear_color_stop(background.opacity(to_alpha), 1.0),
                )),
        );
    }
    veil.into_any_element()
}

/// Placeholder turns for a cold session open.
///
/// `select_session_with_history` clears the timeline and sets `agent_loading`,
/// so the center pane holds nothing until the authoritative fetch lands. A
/// cached switch never reaches this: `restore_agent_session_view` renders the
/// cached turns and clears the flag instead. Turn heights are measured and
/// virtualized, so the placeholder approximates a short conversation rather
/// than predicting it — it must never write into the row-size table.
pub(in crate::app) fn skeleton_conversation(
    content_max_width: Option<f32>,
    strings: &'static Strings,
    cx: &App,
) -> AnyElement {
    /// Per turn: the User bubble's width, then the Agent answer's line widths,
    /// as fractions of the content column. A zero ends the answer.
    const TURNS: [(f32, [f32; 3]); 2] = [(0.42, [0.94, 0.86, 0.52]), (0.56, [0.90, 0.72, 0.0])];
    let mut column = v_flex().w_full().min_w_0().gap_8();
    for (bubble_width, answer_widths) in TURNS {
        column = column
            .child(
                v_flex().w_full().min_w_0().items_end().child(
                    v_flex()
                        .w(relative(bubble_width))
                        .min_w_0()
                        .gap_2()
                        .child(skeleton::skeleton_bar(12.0, 1.0, cx))
                        .child(skeleton::skeleton_bar(12.0, 0.66, cx)),
                ),
            )
            .child(
                v_flex().w_full().min_w_0().items_start().gap_2().children(
                    answer_widths
                        .into_iter()
                        .filter(|width| *width > 0.0)
                        .map(|width| skeleton::skeleton_bar(12.0, width, cx)),
                ),
            );
    }
    v_flex()
        .size_full()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .px_4()
        .py_4()
        .gap_3()
        .child(
            // The placeholder explains the shape; this line says which wait it
            // is, and carries the state for assistive technology.
            h_flex()
                .w_full()
                .flex_none()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new().xsmall())
                .child(strings.agent_loading_session),
        )
        .child(
            h_flex().w_full().min_w_0().justify_center().child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .when_some(content_max_width, |this, max| this.max_w(px(max)))
                    .child(column),
            ),
        )
        .into_any_element()
}

pub(in crate::app) fn timeline_streaming_agent_row<'a>(
    turn: &'a TimelineConversationTurn,
    row_id: &str,
) -> Option<&'a TimelineRow> {
    turn.conclusion_row
        .iter()
        .chain(turn.process_rows.iter().rev())
        .find(|row| row.id == row_id && row.kind == TimelineRowKind::AgentMessage && row.streaming)
}

pub(in crate::app) fn timeline_streaming_reasoning_row<'a>(
    turn: &'a TimelineConversationTurn,
    row_id: &str,
) -> Option<&'a TimelineRow> {
    turn.process_rows
        .iter()
        .rev()
        .find(|row| row.id == row_id && row.kind == TimelineRowKind::Reasoning && row.streaming)
}

pub(in crate::app) fn streaming_timeline_row_body_len(
    turn: &TimelineConversationTurn,
    state: &StreamingRowStateCache,
) -> Option<usize> {
    if state.row_id == format!("reasoning-live:{}", turn.id) {
        return turn.live_status.as_ref().map(String::len);
    }
    timeline_streaming_agent_row(turn, &state.row_id)
        .or_else(|| timeline_streaming_reasoning_row(turn, &state.row_id))
        .map(|row| row.body.len())
}

pub(in crate::app) fn show_agent_answer_actions(
    conversation_conclusion: bool,
    row: &TimelineRow,
) -> bool {
    conversation_conclusion && !row.streaming && !row.body.is_empty()
}

/// Whether a row holds conversation text the find bar and the session search
/// index may match.
///
/// Search covers prose only: what the user wrote, what the agent answered, and
/// the reasoning or plan text behind it. Tool calls, commands, file operations,
/// notices and the cards around them are activity, not searchable content, so a
/// query never lands on a tool name or a command line.
pub(in crate::app) fn timeline_row_is_search_text(kind: TimelineRowKind) -> bool {
    matches!(
        kind,
        TimelineRowKind::UserMessage
            | TimelineRowKind::AgentMessage
            | TimelineRowKind::Reasoning
            | TimelineRowKind::Plan
    )
}

pub(in crate::app) fn session_search_documents(
    items: &[TimelineItem],
) -> Vec<SessionSearchDocument> {
    let timestamps = items
        .iter()
        .map(|item| (item.id.to_string(), item.timestamp_ms))
        .collect::<BTreeMap<_, _>>();
    let mut documents = Vec::new();
    for turn in timeline_conversation_turns(items, Some(AgentSessionState::Idle), false) {
        for row in turn
            .user_row
            .into_iter()
            .chain(turn.process_rows)
            .chain(turn.conclusion_row)
        {
            if !timeline_row_is_search_text(row.kind) {
                continue;
            }
            let text = session_search_row_text(&row);
            if text.is_empty() {
                continue;
            }
            let item_id = row.item_ids.last().cloned();
            let timestamp_ms = item_id
                .as_deref()
                .and_then(|id| timestamps.get(id).copied())
                .unwrap_or_default();
            documents.push(SessionSearchDocument {
                turn_id: turn.id.clone(),
                item_id,
                first_sequence: row.first_sequence,
                timestamp_ms,
                text,
            });
        }
    }
    documents
}

/// Scans one query over a snapshot of the search index.
///
/// Pure, so the dialog can run it off the UI thread: the walk covers every
/// indexed document, and doing it in `render` meant paying it once per frame.
/// `sessions` arrives already ordered by recency, and `query` is already
/// normalized by [`normalized_session_search_query`].
pub(in crate::app) fn session_search_scan(
    query: &str,
    sessions: &[SessionSearchScanSession],
) -> Vec<SessionSearchResult> {
    let mut results = Vec::new();
    for session in sessions {
        if query.is_empty() {
            results.push(SessionSearchResult {
                session_id: session.session_id.clone(),
                runtime_id: None,
                host_badge: None,
                agent_id: session.agent_id.clone(),
                session_title: session.session_title.clone(),
                project_name: session.project_name.clone(),
                last_message_at_ms: session.last_message_at_ms,
                excerpt: None,
                target: None,
            });
            continue;
        }
        if !session_search_match_ranges(&session.session_title, query).is_empty() {
            results.push(SessionSearchResult {
                session_id: session.session_id.clone(),
                runtime_id: None,
                host_badge: None,
                agent_id: session.agent_id.clone(),
                session_title: session.session_title.clone(),
                project_name: session.project_name.clone(),
                last_message_at_ms: session.last_message_at_ms,
                excerpt: None,
                target: None,
            });
            if results.len() >= SESSION_SEARCH_RESULT_LIMIT {
                return results;
            }
        }
        for document in session.documents.iter().rev() {
            let Some(excerpt) = session_search_excerpt(&document.text, query) else {
                continue;
            };
            results.push(SessionSearchResult {
                session_id: session.session_id.clone(),
                runtime_id: None,
                host_badge: None,
                agent_id: session.agent_id.clone(),
                session_title: session.session_title.clone(),
                project_name: session.project_name.clone(),
                last_message_at_ms: if document.timestamp_ms > 0 {
                    document.timestamp_ms
                } else {
                    session.last_message_at_ms
                },
                excerpt: Some(excerpt),
                target: Some(SessionSearchTarget {
                    session_id: session.session_id.clone(),
                    turn_id: document.turn_id.clone(),
                    item_id: document.item_id.clone(),
                    first_sequence: document.first_sequence,
                }),
            });
            if results.len() >= SESSION_SEARCH_RESULT_LIMIT {
                return results;
            }
        }
    }
    results
}

pub(in crate::app) fn session_search_row_text(row: &TimelineRow) -> String {
    let title = row.title.trim();
    let body = row.body.trim();
    match (title.is_empty(), body.is_empty(), title == body) {
        (true, true, _) => String::new(),
        (false, true, _) | (false, false, true) => title.to_string(),
        (true, false, _) => body.to_string(),
        (false, false, false) => format!("{title} {body}"),
    }
}

pub(in crate::app) fn normalized_session_search_query(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(in crate::app) fn session_search_match_ranges_with_limit(
    text: &str,
    query: &str,
    limit: usize,
) -> Vec<Range<usize>> {
    if text.is_empty() || query.is_empty() || limit == 0 {
        return Vec::new();
    }

    let folded_query = query.to_lowercase();
    if folded_query.is_empty() {
        return Vec::new();
    }

    // Case folding only moves offsets for cased characters, and most indexed
    // text is either ASCII or has no case at all (CJK). Searching in place
    // avoids copying the whole document plus a per-character offset map for
    // every document a scan touches.
    if text.is_ascii() && folded_query.is_ascii() {
        return ascii_case_insensitive_match_ranges(text, folded_query.as_bytes(), limit);
    }
    if !text.chars().any(char::is_uppercase) {
        return merge_session_search_ranges(
            text.match_indices(&folded_query)
                .take(limit)
                .map(|(start, matched)| start..start + matched.len()),
        );
    }

    session_search_folded_match_ranges(text, &folded_query, limit)
}

/// Byte ranges of the first `limit` case-insensitive occurrences of an ASCII
/// `folded_query` in an ASCII `text`.
pub(in crate::app) fn ascii_case_insensitive_match_ranges(
    text: &str,
    folded_query: &[u8],
    limit: usize,
) -> Vec<Range<usize>> {
    let haystack = text.as_bytes();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut index = 0;
    while ranges.len() < limit && index + folded_query.len() <= haystack.len() {
        if haystack[index..index + folded_query.len()].eq_ignore_ascii_case(folded_query) {
            ranges.push(index..index + folded_query.len());
            index += folded_query.len();
        } else {
            index += 1;
        }
    }
    ranges
}

pub(in crate::app) fn merge_session_search_ranges(
    ranges: impl Iterator<Item = Range<usize>>,
) -> Vec<Range<usize>> {
    let mut merged: Vec<Range<usize>> = Vec::new();
    for next in ranges {
        if let Some(last) = merged.last_mut()
            && last.end >= next.start
        {
            last.end = last.end.max(next.end);
        } else {
            merged.push(next);
        }
    }
    merged
}

/// Folds the whole document before searching, for text where case folding can
/// change offsets. Only mixed-case non-ASCII documents reach this path.
pub(in crate::app) fn session_search_folded_match_ranges(
    text: &str,
    folded_query: &str,
    limit: usize,
) -> Vec<Range<usize>> {
    let mut folded_text = String::new();
    let mut character_ranges = Vec::new();
    for (original_start, character) in text.char_indices() {
        let folded_start = folded_text.len();
        folded_text.extend(character.to_lowercase());
        character_ranges.push((
            folded_start..folded_text.len(),
            original_start..original_start + character.len_utf8(),
        ));
    }

    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (folded_start, _) in folded_text.match_indices(folded_query).take(limit) {
        let folded_end = folded_start + folded_query.len();
        let first_character =
            character_ranges.partition_point(|(folded, _)| folded.end <= folded_start);
        let last_character =
            character_ranges.partition_point(|(folded, _)| folded.start < folded_end);
        if first_character >= character_ranges.len() || last_character == 0 {
            continue;
        }
        let next =
            character_ranges[first_character].1.start..character_ranges[last_character - 1].1.end;
        if let Some(last) = ranges.last_mut()
            && last.end >= next.start
        {
            last.end = last.end.max(next.end);
        } else {
            ranges.push(next);
        }
    }
    ranges
}

/// Every case-insensitive occurrence of `query` in `text`.
///
/// Shared with the code workbench, whose previews search their rendered text
/// with the folding the conversation's find already uses.
pub(crate) fn session_search_match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    session_search_match_ranges_with_limit(text, query, usize::MAX)
}

/// Collapses whitespace runs without the intermediate word vector that
/// `split_whitespace().collect::<Vec<_>>().join(" ")` builds per document.
pub(in crate::app) fn compact_session_search_text(text: &str) -> String {
    let mut compact = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !compact.is_empty() {
            compact.push(' ');
        }
        compact.push_str(word);
    }
    compact
}

pub(in crate::app) fn session_search_excerpt(text: &str, normalized_query: &str) -> Option<String> {
    let compact = compact_session_search_text(text);
    if compact.is_empty() {
        return None;
    }
    let match_range = session_search_match_ranges_with_limit(&compact, normalized_query, 1)
        .into_iter()
        .next()?;
    let match_char = compact[..match_range.start].chars().count();
    let query_chars = compact[match_range].chars().count();
    let chars = compact.chars().collect::<Vec<_>>();
    let context = SESSION_SEARCH_EXCERPT_MAX_CHARS.saturating_sub(query_chars) / 2;
    let start = match_char.saturating_sub(context);
    let end = (match_char + query_chars + context).min(chars.len());
    let mut excerpt = chars[start..end].iter().collect::<String>();
    if start > 0 {
        excerpt.insert_str(0, "...");
    }
    if end < chars.len() {
        excerpt.push_str("...");
    }
    Some(excerpt)
}

pub(in crate::app) fn session_search_highlighted_text(
    text: String,
    query: &str,
    highlight: HighlightStyle,
) -> StyledText {
    let highlights = session_search_match_ranges(&text, query)
        .into_iter()
        .map(|range| (range, highlight));
    StyledText::new(text).with_highlights(highlights)
}

/// Style painted behind one matched keyword.
///
/// Only the keyword is tinted — never the message around it — and the find
/// bar's current match wears solid warning fill paired with warning foreground
/// ink so the active hit stays legible inside a wall of text.
pub(crate) fn session_search_keyword_highlight(active: bool, cx: &App) -> HighlightStyle {
    if active {
        HighlightStyle {
            color: Some(cx.theme().warning_foreground),
            background_color: Some(cx.theme().warning),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        }
    } else {
        HighlightStyle {
            background_color: Some(cx.theme().warning.opacity(0.42)),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        }
    }
}

/// Where one match sits inside a row's text, as a 0..=1 fraction.
///
/// A row taller than the viewport cannot be revealed whole, so the reveal aims
/// at this position rather than at the row's top: the keyword a long answer
/// buries in its middle is exactly what the find bar is looking for.
/// `ordinal` is which occurrence inside the row the find bar is on, so stepping
/// through several hits in one message walks down the message.
pub(in crate::app) fn session_search_match_aim(text: &str, query: &str, ordinal: usize) -> f32 {
    let ranges = session_search_match_ranges(text, query);
    let Some(range) = ranges.get(ordinal).or_else(|| ranges.first()) else {
        return 0.0;
    };
    // Characters, not bytes: a byte offset would overstate how far into a CJK
    // row the match sits, and those rows are the common case here.
    let characters_before = text[..range.start].chars().count();
    let total = text.chars().count();
    if total == 0 {
        return 0.0;
    }
    characters_before as f32 / total as f32
}

/// The smallest vertical scroll delta that puts a match row in view, leaving a
/// margin so the revealed row is not flush against the edge.
///
/// `aim` is where inside the row the keyword sits (see
/// [`session_search_match_aim`]). A row taller than the viewport cannot be
/// shown whole, so the keyword is placed in the upper quarter instead of the
/// row's top. `px(0.0)` means the row is already visible.
pub(in crate::app) fn session_search_reveal_delta(
    bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    aim: f32,
) -> Pixels {
    const REVEAL_MARGIN: f32 = 24.0;
    /// How far down the viewport an aimed keyword lands.
    const REVEAL_AIM_FRACTION: f32 = 0.25;
    let margin = px(REVEAL_MARGIN);
    let visible_top = viewport.top() + margin;
    let visible_bottom = viewport.bottom() - margin;
    let visible_height = visible_bottom - visible_top;
    if bounds.size.height > visible_height {
        let aimed = bounds.top() + bounds.size.height * aim.clamp(0.0, 1.0);
        return visible_top + visible_height * REVEAL_AIM_FRACTION - aimed;
    }
    if bounds.top() < visible_top {
        visible_top - bounds.top()
    } else if bounds.bottom() > visible_bottom {
        visible_bottom - bounds.bottom()
    } else {
        px(0.0)
    }
}

pub(in crate::app) fn agent_turn_is_active(
    agent_turn_pending: bool,
    session_state: Option<AgentSessionState>,
) -> bool {
    agent_turn_pending
        || matches!(
            session_state,
            Some(AgentSessionState::Running | AgentSessionState::NeedsInput)
        )
}

pub(in crate::app) fn reorder_composer_queue_message(
    queue: &mut Vec<ComposerQueueMessage>,
    message_id: u64,
    target_id: u64,
    after: bool,
) -> bool {
    if message_id == target_id {
        return false;
    }
    let Some(source_index) = queue.iter().position(|message| message.id == message_id) else {
        return false;
    };
    let Some(target_session_id) = queue
        .iter()
        .find(|message| message.id == target_id)
        .map(|message| message.session_id.clone())
    else {
        return false;
    };
    if queue[source_index].session_id != target_session_id {
        return false;
    }
    let message = queue.remove(source_index);
    let Some(target_index) = queue.iter().position(|queued| queued.id == target_id) else {
        queue.push(message);
        return false;
    };
    queue.insert(target_index + usize::from(after), message);
    true
}

pub(in crate::app) fn composer_queue_auto_send_enabled(
    manual_session_ids: &BTreeSet<String>,
    session_id: &VibexSessionId,
) -> bool {
    !manual_session_ids.contains(session_id.as_str())
}

pub(in crate::app) fn composer_queue_dispatch_enabled(
    manual_session_ids: &BTreeSet<String>,
    session_id: &VibexSessionId,
    behavior: ComposerQueueDispatchBehavior,
) -> bool {
    matches!(
        behavior,
        ComposerQueueDispatchBehavior::ForceNext | ComposerQueueDispatchBehavior::AfterInterrupt
    ) || composer_queue_auto_send_enabled(manual_session_ids, session_id)
}

pub(in crate::app) fn composer_queue_session_blocks_dispatch(
    behavior: ComposerQueueDispatchBehavior,
    local_turn_pending: bool,
    session_state: Option<AgentSessionState>,
) -> bool {
    let session_blocks = match behavior {
        // A schedule is a promise about a moment in time, so only a turn that
        // is actually occupying the Agent — or a session that can no longer
        // take work — may hold it back. `Initializing` and an unknown snapshot
        // are not work in progress: a deferred new session waits in exactly
        // that state until its first message is submitted, and treating it as
        // busy stranded the very message that would start it.
        ComposerQueueDispatchBehavior::Scheduled => matches!(
            session_state,
            Some(
                AgentSessionState::Running
                    | AgentSessionState::NeedsInput
                    | AgentSessionState::Closed
                    | AgentSessionState::Archived
            )
        ),
        ComposerQueueDispatchBehavior::AfterInterrupt => false,
        // The submission handoff is no longer allowed to guess that a lagging
        // `Running` snapshot is stale: the queue waits for a turn that actually
        // ended normally, and the dispatch fence is what proves a turn already
        // finished when the snapshot is the only thing still saying otherwise.
        ComposerQueueDispatchBehavior::AfterCompletion
        | ComposerQueueDispatchBehavior::Automatic
        | ComposerQueueDispatchBehavior::ForceNext
        | ComposerQueueDispatchBehavior::ExplicitSend => {
            matches!(
                session_state,
                Some(AgentSessionState::Running | AgentSessionState::NeedsInput)
            )
        }
    };
    local_turn_pending || session_blocks
}

/// Whether an auto-dispatched queued message must wait for the latest turn to
/// settle.
///
/// `cached_turn_status` is the completion probe for the session's current
/// revision:
/// - `None` means the outcome has not been observed yet. Auto-send waits rather
///   than guessing, so a session that stopped abnormally can never auto-send.
/// - `Some(None)` means the session has no conversational turn to continue.
/// - `Some(Some(ended_normally))` is the probe's answer.
///
/// Waiting only defers the message: the queue stays armed and is re-evaluated
/// once a later turn is confirmed to have completed normally. It never pauses
/// the queue, because that state is reserved for an explicit user interrupt.
///
/// Explicit actions (`ForceNext`, `AfterInterrupt`, `ExplicitSend`) bypass the
/// wait because the user asked for that message to go out.
pub(in crate::app) fn composer_queue_waits_for_continuation(
    behavior: ComposerQueueDispatchBehavior,
    session_state: Option<AgentSessionState>,
    cached_turn_status: Option<Option<bool>>,
) -> bool {
    let Some(state) = session_state else {
        return false;
    };
    if !matches!(state, AgentSessionState::Idle | AgentSessionState::Error) {
        return false;
    }
    match behavior {
        ComposerQueueDispatchBehavior::Automatic
        | ComposerQueueDispatchBehavior::AfterCompletion => match cached_turn_status {
            // This session revision has not been probed yet. Wait for the probe
            // instead of risking an auto-send after an abnormal stop.
            None => true,
            // An Error session requires continuation even when no
            // conversational turn could be read; only an Idle session confirmed
            // to have no conversational turn has nothing to wait for.
            Some(None) => state == AgentSessionState::Error,
            // Only a confirmed normal completion may auto-send.
            Some(Some(ended_normally)) => !ended_normally,
        },
        // A due schedule is still an automatic send: when the previous turn
        // ended in Error (for example, interrupted on restart) or was confirmed
        // abnormal, wait for the previous turn to recover and finish normally
        // instead of overtaking it.
        ComposerQueueDispatchBehavior::Scheduled => match cached_turn_status {
            Some(Some(true)) => false,
            Some(Some(false)) => true,
            None | Some(None) => state == AgentSessionState::Error,
        },
        // Explicit user actions bypass the wait because the user manually asked
        // for this message to go out.
        ComposerQueueDispatchBehavior::ForceNext
        | ComposerQueueDispatchBehavior::AfterInterrupt
        | ComposerQueueDispatchBehavior::ExplicitSend => false,
    }
}

/// Whether a dispatch behavior is the reader's own instruction about one
/// message.
///
/// An explicit send is the one gesture allowed to overtake the queue and its
/// dispatch fence. A head that carries a deadline is always dispatched as
/// `Scheduled`, so a schedule never inherits this bypass and always waits for
/// the entries in front of it.
pub(in crate::app) fn composer_queue_behavior_is_explicit(
    behavior: ComposerQueueDispatchBehavior,
) -> bool {
    matches!(
        behavior,
        ComposerQueueDispatchBehavior::ForceNext
            | ComposerQueueDispatchBehavior::AfterInterrupt
            | ComposerQueueDispatchBehavior::ExplicitSend
    )
}

/// Whether the message the pre-send queue handed over last is still holding it
/// back.
///
/// The queue is one ordered list and advances one message at a time: after an
/// entry leaves it, the entries behind it wait while that message's turn still
/// occupies its session — a local submission in flight, a running or parked
/// Agent, or a session that has not settled yet. The judgment is the session's
/// own state, never an asynchronous probe: a fence the workbench cannot resolve
/// would strand every message behind it, including messages of other sessions,
/// which is exactly what the queue must never do. A settled session
/// (`Idle`/`Error`), a closed or archived one, and one the workbench no longer
/// tracks all stop holding the queue.
pub(in crate::app) fn composer_queue_fence_waits(
    turn_pending: bool,
    session_state: Option<AgentSessionState>,
) -> bool {
    if turn_pending {
        return true;
    }
    match session_state {
        Some(AgentSessionState::Idle | AgentSessionState::Error) => false,
        Some(AgentSessionState::Closed | AgentSessionState::Archived) => false,
        // Running, `NeedsInput` and Initializing all mean a turn is, or is
        // about to be, occupying the session.
        Some(_) => true,
        None => false,
    }
}

/// How the timeline should record a queued message that is dispatched now.
///
/// The queue's resend action cancels the running turn before it delivers the
/// message, so the user item keeps that history instead of reading as an
/// ordinary prompt that happened to follow an interrupted turn.
pub(in crate::app) fn composer_queue_message_delivery(
    behavior: ComposerQueueDispatchBehavior,
) -> UserMessageDelivery {
    match behavior {
        ComposerQueueDispatchBehavior::AfterInterrupt => UserMessageDelivery::Resend,
        ComposerQueueDispatchBehavior::Automatic
        | ComposerQueueDispatchBehavior::Scheduled
        | ComposerQueueDispatchBehavior::ForceNext
        | ComposerQueueDispatchBehavior::AfterCompletion
        | ComposerQueueDispatchBehavior::ExplicitSend => UserMessageDelivery::Prompt,
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn auto_continue_should_start(
    enabled: bool,
    session_state: AgentSessionState,
    latest_turn_ended_normally: Option<bool>,
    session_turn_pending: bool,
    current_turn_paused: bool,
    handled_turn_updated_at_ms: Option<i64>,
    session_updated_at_ms: i64,
    paused: bool,
) -> bool {
    enabled
        && agent_session_turn_requires_continuation(session_state, latest_turn_ended_normally)
        && !session_turn_pending
        && !current_turn_paused
        && handled_turn_updated_at_ms != Some(session_updated_at_ms)
        && !paused
}

/// Whether a snapshot moved a session from a settled turn into a new one.
///
/// A stop's pause belongs to the turn the reader stopped. A session that was
/// resting and is now working again has started a different turn, and the pause
/// no longer holds anything back; a session that is already working only changed
/// revision within the turn it was stopped in, so its pause has to survive the
/// snapshot.
pub(in crate::app) fn session_snapshot_starts_a_turn(
    previous: AgentSessionState,
    current: AgentSessionState,
) -> bool {
    matches!(previous, AgentSessionState::Idle | AgentSessionState::Error)
        && matches!(
            current,
            AgentSessionState::Running | AgentSessionState::Initializing
        )
}

pub(in crate::app) fn restored_auto_continue_session_ids(
    state: &SessionUiState,
) -> BTreeSet<String> {
    state
        .auto_continue_session_overrides
        .iter()
        .filter(|(_, enabled)| **enabled)
        .map(|(session_id, _)| session_id.clone())
        .collect()
}

/// The one line a failover prompt reads as.
///
/// It names both Providers and the countdown, and deliberately asks nothing:
/// silence is the default, so the line states what will happen rather than
/// waiting for a reply it may never get.
pub(in crate::app) fn failover_prompt_label(
    locale: locale::ResolvedLocale,
    model: &str,
    from_name: &str,
    to_name: &str,
    remaining_seconds: u8,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!(
            "Provider {from_name} failed. Switching {model} to {to_name} in {remaining_seconds}s."
        ),
        locale::ResolvedLocale::ZhCn => format!(
            "供应商 {from_name} 请求异常，{remaining_seconds} 秒后将 {model} 切换到 {to_name}。"
        ),
        locale::ResolvedLocale::ZhTw => format!(
            "供應商 {from_name} 請求異常，{remaining_seconds} 秒後將 {model} 切換到 {to_name}。"
        ),
        _ => format!(
            "Provider {from_name} failed. Switching {model} to {to_name} in {remaining_seconds}s."
        ),
    }
}

/// The line a completed switch leaves in the conversation.
pub(in crate::app) fn failover_switched_label(
    locale: locale::ResolvedLocale,
    model: &str,
    from_name: &str,
    to_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => {
            format!("Route group switched {model} from {from_name} to {to_name}.")
        }
        locale::ResolvedLocale::ZhCn => {
            format!("路由组已将 {model} 从 {from_name} 切换到 {to_name}。")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("路由組已將 {model} 從 {from_name} 切換到 {to_name}。")
        }
        _ => {
            format!("Route group switched {model} from {from_name} to {to_name}.")
        }
    }
}

pub(in crate::app) fn auto_continue_countdown_label(
    locale: locale::ResolvedLocale,
    remaining_seconds: u8,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("Continue ({remaining_seconds}s)"),
        locale::ResolvedLocale::ZhCn => format!("继续（{remaining_seconds} 秒）"),
        locale::ResolvedLocale::ZhTw => format!("繼續（{remaining_seconds} 秒）"),
        _ => format!("Continue ({remaining_seconds}s)"),
    }
}

#[derive(Clone)]
pub(in crate::app) struct SidebarSessionDrag {
    pub(in crate::app) source_runtime_id: String,
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) session_ids: Vec<String>,
    pub(in crate::app) workspace_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) label: SharedString,
    pub(in crate::app) agent_id: String,
    pub(in crate::app) pinned: bool,
    /// The group whose member row the drag started on, if any.
    ///
    /// A group paints its members from its own order, so a drag that starts on
    /// one of those rows reorders the group rather than the band of rows the
    /// placement tree puts behind it.
    pub(in crate::app) group_id: Option<String>,
}

impl Render for SidebarSessionDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .when(self.pinned, |this| {
                this.child(
                    sidebar_icon("icons/vibex/pin.svg")
                        .size(px(12.0))
                        .text_color(cx.theme().warning),
                )
            })
            .child(sidebar_agent_logo(&self.agent_id, false, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .child(self.label.clone()),
            )
            .when(self.session_ids.len() > 1, |this| {
                this.child(sidebar_drag_count_badge(self.session_ids.len(), cx))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarSessionDropTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarSessionDragState {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) workspace_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) session_ids: Vec<String>,
    pub(in crate::app) original_ids: Vec<String>,
    pub(in crate::app) preview_ids: Vec<String>,
    pub(in crate::app) flat_preview_enabled: bool,
    /// The group the drag started in, when it started on one of its member
    /// rows. Such a drag reorders that group; a drop outside it still leaves.
    pub(in crate::app) group_id: Option<String>,
}

#[derive(Clone)]
pub(in crate::app) struct SidebarWorkspaceDrag {
    pub(in crate::app) source_runtime_id: String,
    pub(in crate::app) workspace_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) label: SharedString,
}

impl Render for SidebarWorkspaceDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(SIDEBAR_WORKSPACE_ROW_HEIGHT))
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(sidebar_icon("icons/vibex/git-branch.svg").size(px(14.0)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(self.label.clone()),
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarWorkspaceDropTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) workspace_id: String,
    pub(in crate::app) after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarWorkspaceDragState {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) workspace_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) original_ids: Vec<String>,
    pub(in crate::app) preview_ids: Vec<String>,
}

#[derive(Clone)]
pub(in crate::app) struct SidebarProjectDrag {
    pub(in crate::app) source_runtime_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) project_ids: Vec<String>,
    pub(in crate::app) label: SharedString,
}

impl Render for SidebarProjectDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(sidebar_icon("icons/vibex/boxes.svg"))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_semibold()
                    .child(self.label.clone()),
            )
            .when(self.project_ids.len() > 1, |this| {
                this.child(sidebar_drag_count_badge(self.project_ids.len(), cx))
            })
    }
}

#[derive(Clone)]
pub(in crate::app) struct SidebarRuntimeSectionDrag {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) label: SharedString,
    pub(in crate::app) os_kind: vibex_topbar_ui::RuntimeOsKind,
    pub(in crate::app) is_local: bool,
    pub(in crate::app) is_online: bool,
}

impl Render for SidebarRuntimeSectionDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .min_w_0()
            .gap_2()
            .px_2p5()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(VibexWorkbench::render_aggregated_runtime_os_icon(
                self.os_kind,
                self.is_local,
                self.is_online,
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_semibold()
                    .child(self.label.clone()),
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarRuntimeDropTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) after: bool,
}

pub(in crate::app) fn runtime_reorder_would_change(
    ordered_ids: &[String],
    dragged_id: &str,
    target_id: &str,
    after: bool,
) -> bool {
    if dragged_id == target_id {
        return false;
    }
    let Some(from_idx) = ordered_ids.iter().position(|id| id == dragged_id) else {
        return false;
    };
    let mut next = ordered_ids.to_vec();
    let moved = next.remove(from_idx);
    let Some(target_idx) = next.iter().position(|id| id == target_id) else {
        return false;
    };
    next.insert(target_idx + usize::from(after), moved);
    next != ordered_ids
}

pub(in crate::app) fn resolve_runtime_drop_target(
    ordered_ids: &[String],
    dragged_id: &str,
    target_id: &str,
    prefer_after: bool,
    allow_flip_for_adjacent: bool,
) -> Option<SidebarRuntimeDropTarget> {
    if dragged_id == target_id {
        return None;
    }
    if runtime_reorder_would_change(ordered_ids, dragged_id, target_id, prefer_after) {
        return Some(SidebarRuntimeDropTarget {
            runtime_id: target_id.to_string(),
            after: prefer_after,
        });
    }
    if allow_flip_for_adjacent
        && runtime_reorder_would_change(ordered_ids, dragged_id, target_id, !prefer_after)
    {
        return Some(SidebarRuntimeDropTarget {
            runtime_id: target_id.to_string(),
            after: !prefer_after,
        });
    }
    None
}

#[derive(Clone)]
pub(in crate::app) struct SidebarTopNavDrag {
    pub(in crate::app) item: SidebarTopNavItem,
    pub(in crate::app) label: SharedString,
    pub(in crate::app) icon_name: Option<IconName>,
    pub(in crate::app) icon_path: Option<&'static str>,
}

impl Render for SidebarTopNavDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = if let Some(icon_name) = self.icon_name.clone() {
            Icon::new(icon_name).size(px(16.0))
        } else if let Some(path) = self.icon_path {
            Icon::default().path(path).size(px(16.0))
        } else {
            Icon::new(IconName::Settings).size(px(16.0))
        };
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(32.0))
            .min_w_0()
            .gap_2()
            .px_2p5()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(icon)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(self.label.clone()),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct SidebarTopNavDropTarget {
    pub(in crate::app) item: SidebarTopNavItem,
    pub(in crate::app) after: bool,
}

pub(in crate::app) fn top_nav_reorder_would_change(
    visible_order: &[SidebarTopNavItem],
    dragged: SidebarTopNavItem,
    target: SidebarTopNavItem,
    after: bool,
) -> bool {
    if dragged == target {
        return false;
    }
    let Some(from_idx) = visible_order.iter().position(|&item| item == dragged) else {
        return false;
    };
    let mut next = visible_order.to_vec();
    let moved = next.remove(from_idx);
    let Some(target_idx) = next.iter().position(|&item| item == target) else {
        return false;
    };
    next.insert(target_idx + usize::from(after), moved);
    next != visible_order
}

pub(in crate::app) fn resolve_top_nav_drop_target(
    visible_order: &[SidebarTopNavItem],
    dragged: SidebarTopNavItem,
    target: SidebarTopNavItem,
    prefer_after: bool,
    allow_flip_for_adjacent: bool,
) -> Option<SidebarTopNavDropTarget> {
    if dragged == target {
        return None;
    }
    if top_nav_reorder_would_change(visible_order, dragged, target, prefer_after) {
        return Some(SidebarTopNavDropTarget {
            item: target,
            after: prefer_after,
        });
    }
    if allow_flip_for_adjacent
        && top_nav_reorder_would_change(visible_order, dragged, target, !prefer_after)
    {
        return Some(SidebarTopNavDropTarget {
            item: target,
            after: !prefer_after,
        });
    }
    None
}

pub(in crate::app) fn repo_hub_tab_from_default(tab: RepoHubDefaultTab) -> vibex_ui::RepoHubTab {
    match tab {
        RepoHubDefaultTab::ChangeRequests => vibex_ui::RepoHubTab::ChangeRequests,
        RepoHubDefaultTab::Issues => vibex_ui::RepoHubTab::Issues,
        RepoHubDefaultTab::CiRuns => vibex_ui::RepoHubTab::CiRuns,
        RepoHubDefaultTab::Releases => vibex_ui::RepoHubTab::Releases,
        RepoHubDefaultTab::Projects => vibex_ui::RepoHubTab::Projects,
        RepoHubDefaultTab::Automation => vibex_ui::RepoHubTab::Automation,
    }
}

pub(in crate::app) fn normalize_sidebar_scroll_offset_y(offset_y: Pixels) -> Pixels {
    let y = f32::from(offset_y);
    if y.is_finite() {
        px(y.min(0.0))
    } else {
        px(0.0)
    }
}

pub(in crate::app) fn clamp_sidebar_scroll_offset_y(
    saved_y: Pixels,
    max_offset_y: Pixels,
) -> Pixels {
    let normalized = normalize_sidebar_scroll_offset_y(saved_y);
    let max_y = f32::from(max_offset_y);
    let min_y = if max_y.is_finite() {
        -max_y.max(0.0)
    } else {
        0.0
    };
    normalized.clamp(px(min_y), px(0.0))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarProjectDropTarget {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarProjectDragState {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) project_id: String,
    pub(in crate::app) project_ids: Vec<String>,
    pub(in crate::app) original_ids: Vec<String>,
    pub(in crate::app) preview_ids: Vec<String>,
    pub(in crate::app) flat_preview_enabled: bool,
}

#[derive(Clone)]
pub(in crate::app) struct SidebarFolderDrag {
    pub(in crate::app) source_runtime_id: String,
    pub(in crate::app) folder_id: String,
    pub(in crate::app) scope: SidebarOrganizationScope,
    pub(in crate::app) label: SharedString,
}

impl Render for SidebarFolderDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(Icon::new(IconName::Folder).small())
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(self.label.clone()),
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct SidebarFolderDragState {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) folder_id: String,
    pub(in crate::app) scope: SidebarOrganizationScope,
}

#[derive(Clone)]
pub(in crate::app) struct SidebarGroupDrag {
    pub(in crate::app) source_runtime_id: String,
    pub(in crate::app) group_id: String,
    pub(in crate::app) label: SharedString,
    pub(in crate::app) member_count: usize,
}

impl Render for SidebarGroupDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(SIDEBAR_DRAG_PREVIEW_WIDTH))
            .h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .min_w_0()
            .gap_2()
            .px_2()
            .rounded(px(8.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(sidebar_icon("icons/vibex/layers.svg").size(px(14.0)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .child(self.label.clone()),
            )
            .when(self.member_count > 1, |this| {
                this.child(sidebar_drag_count_badge(self.member_count, cx))
            })
    }
}

/// Everything one session-group tab draws, resolved once per frame.
///
/// A tab is a sidebar session row in a narrower lane: the same Agent mark, the
/// same title under the same running sweep, and the session's own state on the
/// right. The projection is resolved here, while the pane's members are being
/// read, so the tab renderer never re-derives a state the row already knows.
pub(in crate::app) struct SessionGroupTabState {
    pub(in crate::app) session_id: String,
    pub(in crate::app) title: String,
    pub(in crate::app) agent_id: String,
    /// The state the tab shows, which folds in the optimistic local dispatch
    /// and the requests parked on the user the way [`sidebar_session_display_state`]
    /// does for a row.
    pub(in crate::app) display_state: AgentSessionState,
    pub(in crate::app) auto_continue_enabled: bool,
    pub(in crate::app) has_unread_completion: bool,
}

/// Everything one sidebar status column draws, resolved once per row.
///
/// Every row that lists a session paints the column from this one description —
/// the session's own mark, the label or time beside it, and the marks that are
/// not its state: a paused auto-continue, an unread completion, a failure, a
/// pin. A delegated child row fills the same fields from its own session
/// snapshot, so the two lanes cannot drift into two schemes; the one field it
/// leaves empty is the unread completion, which its parent's row already
/// reports.
pub(in crate::app) struct SidebarSessionStatusColumn {
    /// The row's key: scopes the column's element ids and the one mark that
    /// moves.
    pub(in crate::app) prefix: &'static str,
    pub(in crate::app) runtime_id: Option<String>,
    pub(in crate::app) is_focal: bool,
    pub(in crate::app) session_id: String,
    /// The state the column reports, after the row's own projection.
    pub(in crate::app) display_state: AgentSessionState,
    pub(in crate::app) auto_continue_enabled: bool,
    pub(in crate::app) auto_continue_paused: bool,
    /// The session's last message, for the time the column falls back to.
    pub(in crate::app) last_message_at_ms: i64,
    /// The hour a queued send still waits for, when the row reports one.
    pub(in crate::app) scheduled_at_ms: Option<i64>,
    pub(in crate::app) has_unread_completion: bool,
    pub(in crate::app) pinned: bool,
    /// The hover group whose action cluster paints over this column, for the
    /// rows that own one.
    pub(in crate::app) hover_group: Option<SharedString>,
}

/// Which split workspace a pane, a pane view or a tab drag belongs to.
///
/// The pane layout used to be a session group's alone; it is now a
/// [`PaneLayout`] that a group owns, or that exists on its own. Every per-pane
/// cache and every pane gesture names its host, because pane ids only repeat
/// across hosts — every layout's first pane is `SESSION_GROUP_MAIN_PANE_ID`.
///
/// Work that belongs to the *group* rather than to its layout — syncing the
/// user's group to the runtime, invalidating the sidebar, membership — runs
/// only for [`PaneHostKey::Group`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::app) enum PaneHostKey {
    /// A session group's workspace, persisted (and synced) with the group.
    Group(String),
    /// An ad-hoc split opened on the plain session view (Alt-click, "Open in
    /// split", a drop on the view's edge), held in
    /// [`VibexWorkbench::ad_hoc_pane_layout`]. Its sessions need share no
    /// group, project or Worktree. It is local to this desktop: saved in
    /// `DesktopUiStateV1::session_split`, never synced to mobile or remote
    /// clients and never written into the sidebar organization.
    AdHoc,
}
