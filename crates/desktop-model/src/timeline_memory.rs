//! Pure resident-byte estimation for timeline items, elicitations, and turns.

use vibex_core::{ElicitationFieldKind, TimelineItem, TimelinePayload};

use crate::{TimelineConversationTurn, TimelineRow};

pub fn timeline_items_resident_bytes(items: &[TimelineItem]) -> usize {
    items
        .iter()
        .map(timeline_item_resident_bytes)
        .fold(0_usize, usize::saturating_add)
}

pub fn timeline_item_resident_bytes(item: &TimelineItem) -> usize {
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

pub fn elicitation_field_kind_resident_bytes(kind: &ElicitationFieldKind) -> usize {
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

pub fn elicitation_answer_resident_bytes(answer: &vibex_core::ElicitationAnswerValue) -> usize {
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

pub fn timeline_conversation_turn_resident_bytes(turn: &TimelineConversationTurn) -> usize {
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
