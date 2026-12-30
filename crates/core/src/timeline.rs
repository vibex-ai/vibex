use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use similar::TextDiff;

use crate::agent_config::AgentId;
use crate::elicitation::{ElicitationRequest, ElicitationResolution};
use crate::ids::{
    CorrelationId, ProviderProfileId, RuntimeBindingId, TimelineItemId, VibexSessionId,
};
use crate::permission::{PermissionRequest, PermissionResolution};
use crate::ui_surface::{UiSurfaceActionPayload, UiSurfacePayload};
use crate::{RuntimeAuthSource, RuntimeModelSelection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineSource {
    User,
    Agent,
    System,
    Provider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineItemKind {
    UserMessage,
    AgentMessageDelta,
    AgentMessage,
    Reasoning,
    Plan,
    Goal,
    ToolCall,
    Command,
    FileOperation,
    WebSearch,
    TodoUpdate,
    Collaboration,
    ImageGeneration,
    GitNotice,
    SystemNotice,
    PermissionRequest,
    PermissionResolution,
    ElicitationRequest,
    ElicitationResolution,
    UiSurface,
    UiSurfaceAction,
    Retry,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineRedactionState {
    None,
    Redacted,
    ContainsRedactions,
}

/// How much of a timeline item's payload a read carries.
///
/// Timeline content is read in two depths. `Summary` is what a page or a live
/// event ships by default: every field the conversation projection needs, and
/// none of the unbounded tool detail. `Detail` is the whole payload, fetched
/// one item at a time when a reader opens a tool activity.
///
/// The split exists because the heavy fields are tool detail rather than
/// conversation: file snapshots (`oldText`/`newText`/`patch`) are as large as
/// the files they describe and raw extension output is bounded per block but
/// multiplied across a long turn, while a collapsed activity row only ever
/// needs the path, action, and bounded input summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelinePayloadDepth {
    /// Conversation-complete payload with tool detail withheld.
    Summary,
    /// The full payload, including tool output and file snapshots.
    ///
    /// This is the deserialization default so that a payload read straight out
    /// of durable storage — which is always complete — is not mistaken for a
    /// stripped one and re-fetched.
    #[default]
    Detail,
}

const TURN_ATTRIBUTION_LABEL_LIMIT: usize = 160;
const TURN_ATTRIBUTION_MODEL_ID_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnExecutionAttribution {
    pub agent_id: AgentId,
    pub auth_source: RuntimeAuthSource,
    pub model: RuntimeModelSelection,
    pub effective_model_id: Option<String>,
    pub binding_id: RuntimeBindingId,
    pub activation_generation: i64,
    pub agent_label: String,
    pub auth_source_label: String,
    pub model_label: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnExecutionAttributionWire {
    agent_id: AgentId,
    auth_source: Option<RuntimeAuthSource>,
    provider_profile_id: Option<ProviderProfileId>,
    model: Option<RuntimeModelSelection>,
    model_id: Option<String>,
    effective_model_id: Option<String>,
    binding_id: RuntimeBindingId,
    activation_generation: i64,
    agent_label: String,
    #[serde(alias = "providerProfileLabel")]
    auth_source_label: String,
    model_label: String,
}

impl<'de> Deserialize<'de> for TurnExecutionAttribution {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = TurnExecutionAttributionWire::deserialize(deserializer)?;
        let auth_source = wire
            .auth_source
            .or_else(|| {
                wire.provider_profile_id
                    .map(RuntimeAuthSource::provider_profile)
            })
            .ok_or_else(|| serde::de::Error::missing_field("authSource"))?;
        let model = wire
            .model
            .or_else(|| wire.model_id.clone().map(RuntimeModelSelection::explicit))
            .ok_or_else(|| serde::de::Error::missing_field("model"))?;
        Self::new(
            wire.agent_id,
            auth_source,
            model,
            wire.effective_model_id.or(wire.model_id),
            wire.binding_id,
            wire.activation_generation,
            wire.agent_label,
            wire.auth_source_label,
            wire.model_label,
        )
        .ok_or_else(|| serde::de::Error::custom("invalid turn execution attribution"))
    }
}

impl TurnExecutionAttribution {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        agent_id: AgentId,
        auth_source: RuntimeAuthSource,
        model: RuntimeModelSelection,
        effective_model_id: Option<String>,
        binding_id: RuntimeBindingId,
        activation_generation: i64,
        agent_label: impl Into<String>,
        auth_source_label: impl Into<String>,
        model_label: impl Into<String>,
    ) -> Option<Self> {
        if activation_generation < 0 {
            return None;
        }
        let model = match model {
            RuntimeModelSelection::Explicit { model_id } => RuntimeModelSelection::Explicit {
                model_id: bounded_attribution_value(model_id, TURN_ATTRIBUTION_MODEL_ID_LIMIT)?,
            },
            RuntimeModelSelection::AgentDefault => RuntimeModelSelection::AgentDefault,
        };
        let effective_model_id = match effective_model_id {
            Some(model_id) => Some(bounded_attribution_value(
                model_id,
                TURN_ATTRIBUTION_MODEL_ID_LIMIT,
            )?),
            None => None,
        };
        let agent_label = bounded_attribution_value(agent_label, TURN_ATTRIBUTION_LABEL_LIMIT)?;
        let auth_source_label =
            bounded_attribution_value(auth_source_label, TURN_ATTRIBUTION_LABEL_LIMIT)?;
        let model_label = bounded_attribution_value(model_label, TURN_ATTRIBUTION_LABEL_LIMIT)?;
        Some(Self {
            agent_id,
            auth_source,
            model,
            effective_model_id,
            binding_id,
            activation_generation,
            agent_label,
            auth_source_label,
            model_label,
        })
    }

    pub fn view(&self) -> TurnExecutionAttributionView {
        TurnExecutionAttributionView {
            agent_label: self.agent_label.clone(),
            auth_source_label: self.auth_source_label.clone(),
            auth_source: Some(self.auth_source.clone()),
            model_label: self.model_label.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnExecutionAttributionView {
    pub agent_label: String,
    #[serde(alias = "providerProfileLabel")]
    pub auth_source_label: String,
    /// The account `auth_source_label` names, when the writer knew it.
    ///
    /// The label is written by the runtime in English, but an Agent account is
    /// the product's own concept rather than a name the reader chose, so a
    /// client that renders a locale names it from the kind instead. Absent on
    /// records written before the kind travelled with the label, and then the
    /// label is all there is to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_source: Option<RuntimeAuthSource>,
    pub model_label: String,
}

fn bounded_attribution_value(value: impl Into<String>, limit: usize) -> Option<String> {
    let value = value.into();
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    Some(bounded_event_bytes(value, limit).0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageAttachment {
    pub label: String,
    pub mime_type: Option<String>,
    pub uri: Option<String>,
    #[serde(default)]
    pub inline_text_offset: Option<u32>,
}

impl MessageAttachment {
    /// The words this attachment contributes to a one-line projection of its
    /// message.
    ///
    /// A picture pasted into a composer carries a label and often no prose at
    /// all, so a projection that kept only the text would leave a session with
    /// nothing to name it — or, when the reader wrote around the picture, a
    /// sentence that starts where the picture was. The label is what the client
    /// that wrote the message drew in its place, so it is what every other
    /// client puts back. An attachment that arrived without one is still named
    /// by what it is.
    pub fn display_label(&self) -> &str {
        let label = self.label.trim();
        if !label.is_empty() {
            return label;
        }
        if is_pasted_text_attachment(self) {
            return "Pasted text";
        }
        if self
            .mime_type
            .as_deref()
            .is_some_and(|mime| has_ascii_prefix_ignore_case(mime.trim(), b"image/"))
            || self.uri.as_deref().is_some_and(is_data_image_uri)
        {
            "Image"
        } else {
            "Attachment"
        }
    }
}

/// A user message projected to one line of display text.
///
/// This is the projection a session title, a sidebar row or a search excerpt
/// reads: the message the way the reader composed it, with every attachment
/// standing where it sat. `inline_text_offset` is in UTF-16 units into `text`,
/// the same units every client writes, and an attachment that carries no offset
/// is appended in the order it was sent — which is where a reader that cannot
/// place it has always found it.
///
/// A message that is only pictures therefore projects to their labels rather
/// than to nothing, which is what keeps a pasted screenshot from leaving a
/// blank row behind.
pub fn user_message_display_text(text: &str, attachments: &[MessageAttachment]) -> String {
    if attachments.is_empty() {
        return text.to_string();
    }
    // The offsets are the wire's, so they are sorted rather than trusted: a
    // message can carry several, and the text is walked once, left to right.
    let mut placed = attachments
        .iter()
        .enumerate()
        .filter_map(|(index, attachment)| {
            attachment
                .inline_text_offset
                .map(|offset| (offset as usize, index, attachment))
        })
        .collect::<Vec<_>>();
    placed.sort_by_key(|(offset, index, _)| (*offset, *index));

    let mut body = String::with_capacity(text.len() + attachments.len() * 12);
    let mut cursor = 0usize;
    for (offset, _, attachment) in placed {
        let byte = utf16_offset_to_byte(text, offset).clamp(cursor, text.len());
        body.push_str(&text[cursor..byte]);
        cursor = byte;
        push_display_word(&mut body, attachment.display_label());
        // What follows is appended after this, and a row draws the label as
        // prose: without a space of its own it fuses with the next word
        // (`shot.png世界`).
        if text[cursor..]
            .chars()
            .next()
            .is_some_and(|character| !character.is_whitespace())
        {
            body.push(' ');
        }
    }
    body.push_str(&text[cursor..]);
    for attachment in attachments
        .iter()
        .filter(|attachment| attachment.inline_text_offset.is_none())
    {
        push_display_word(&mut body, attachment.display_label());
    }
    body
}

/// Append a word, one space apart from whatever it follows.
///
/// The wire text separates a picture from its neighbours the way the client
/// that wrote it did, so the space a reader expects on the left is supplied
/// here when the text before it does not already end in whitespace.
fn push_display_word(body: &mut String, word: &str) {
    if !body.is_empty() && !body.ends_with(char::is_whitespace) {
        body.push(' ');
    }
    body.push_str(word);
}

/// The byte index in `text` of a UTF-16 offset, clamped to its length.
///
/// `inline_text_offset` is counted in UTF-16 units because that is what the
/// other clients count in; the buffer counts bytes, and a message full of CJK
/// is where the two disagree.
pub fn utf16_offset_to_byte(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let mut utf16 = 0usize;
    for (byte, character) in text.char_indices() {
        let next = utf16 + character.len_utf16();
        if offset < next {
            return byte;
        }
        if offset == next {
            return byte + character.len_utf8();
        }
        utf16 = next;
    }
    text.len()
}

/// How a user message reached the Agent's turn.
///
/// The timeline keeps the delivery because it is the only durable evidence of
/// whether a message opened its own turn, interrupted the running one, or was
/// injected into it. Readers that predate the field see [`Self::Prompt`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserMessageDelivery {
    /// An ordinary prompt that claimed its own turn.
    #[default]
    Prompt,
    /// A queued message injected into the turn that was already running.
    Steer,
    /// A queued message that interrupted the running turn and claimed a new one.
    Resend,
}

impl UserMessageDelivery {
    pub fn is_prompt(&self) -> bool {
        *self == Self::Prompt
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMessagePayload {
    pub text: String,
    pub attachments: Vec<MessageAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<crate::VibexUseMention>,
    #[serde(default, skip_serializing_if = "UserMessageDelivery::is_prompt")]
    pub delivery: UserMessageDelivery,
    /// Who actually authored this message.
    ///
    /// A delegated instruction reaches the provider through the same prompt as
    /// a typed one; without this the transcript would read as if the user had
    /// written their Agent's follow-up themselves. Old rows deserialize as
    /// `legacy_unknown` rather than being guessed from their text.
    #[serde(default)]
    pub provenance: crate::MessageProvenance,
}

impl Default for UserMessagePayload {
    fn default() -> Self {
        Self {
            text: String::new(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            delivery: UserMessageDelivery::Prompt,
            provenance: crate::MessageProvenance::LegacyUnknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessageDeltaPayload {
    pub text_delta: String,
    pub chunk_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<AgentMessagePhase>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMessagePhase {
    Commentary,
    FinalAnswer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessagePayload {
    pub text: String,
    pub is_final: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningPayload {
    pub text: String,
    pub is_final: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanStepPayload {
    pub title: String,
    pub status: PlanStepStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPayload {
    pub title: String,
    pub steps: Vec<PlanStepPayload>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Started,
    Progress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallPayload {
    pub tool_call_id: String,
    pub tool_name: String,
    pub status: ToolCallStatus,
    pub summary: String,
    pub input_summary: Option<String>,
    pub output_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Started,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandPayload {
    pub command: String,
    pub cwd: Option<String>,
    pub status: CommandStatus,
    pub exit_code: Option<i32>,
    pub output_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOperationKind {
    Read,
    Write,
    Edit,
    Delete,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOperationPatchFormat {
    UnifiedDiffV1,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOperationPatch {
    pub format: FileOperationPatchFormat,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOperationPayload {
    pub operation: FileOperationKind,
    pub path: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<FileOperationPatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

impl FileOperationPayload {
    /// The patch this operation is stored with.
    ///
    /// A durable timeline keeps the patch rather than both file snapshots:
    /// the snapshots are exactly as large as the files they describe, while
    /// the patch is what a reader renders and is usually a small fraction of
    /// it. A one-sided change — a file that did not exist before, or was
    /// removed — has no diff to compute, so its patch is synthesized from the
    /// side that does exist. Without that, storing patches would silently
    /// discard the content of every file an Agent created.
    pub fn canonical_patch(&self) -> Option<FileOperationPatch> {
        if let Some(patch) = &self.patch {
            return Some(patch.clone());
        }
        let (old_text, new_text) = (self.old_text.as_deref(), self.new_text.as_deref());
        if old_text.is_some() && new_text.is_some() {
            return self.generated_patch();
        }
        let text = one_sided_patch(old_text.unwrap_or_default(), new_text.unwrap_or_default());
        (!text.is_empty()).then_some(FileOperationPatch {
            format: FileOperationPatchFormat::UnifiedDiffV1,
            text,
        })
    }

    pub fn generated_patch(&self) -> Option<FileOperationPatch> {
        let (Some(old_text), Some(new_text)) = (self.old_text.as_deref(), self.new_text.as_deref())
        else {
            return None;
        };
        if old_text == new_text {
            return None;
        }
        let patch = TextDiff::configure()
            .timeout(Duration::from_millis(500))
            .diff_lines(old_text, new_text)
            .unified_diff()
            .context_radius(3)
            .header("old", "new")
            .to_string();
        (!patch.is_empty()).then_some(FileOperationPatch {
            format: FileOperationPatchFormat::UnifiedDiffV1,
            text: patch,
        })
    }
}

/// Builds the unified diff for a change that only has one side.
///
/// The result uses the same `old`/`new` header pair as
/// [`FileOperationPayload::generated_patch`], so a reader parses both the same
/// way.
fn one_sided_patch(old_text: &str, new_text: &str) -> String {
    let added = old_text.is_empty() && !new_text.is_empty();
    let removed = new_text.is_empty() && !old_text.is_empty();
    if !added && !removed {
        return String::new();
    }
    let body = if added { new_text } else { old_text };
    let lines = body.lines().collect::<Vec<_>>();
    let (from, to) = if added {
        ("-0,0".to_string(), format!("+1,{}", lines.len()))
    } else {
        (format!("-1,{}", lines.len()), "+0,0".to_string())
    };
    let marker = if added { '+' } else { '-' };
    let mut patch = format!("--- old\n+++ new\n@@ {from} {to} @@\n");
    for line in lines {
        patch.push(marker);
        patch.push_str(line);
        patch.push('\n');
    }
    patch
}

/// The event metadata key naming the Claude Code subagent that made a report.
///
/// The value is an opaque reference, never the provider's own tool-call id: it
/// equals the [`CLAUDE_SUBAGENT_REF_META_KEY`] of the `Agent`/`Task` row that
/// launched the subagent, so a reader can place the report under that row.
pub const CLAUDE_PARENT_TOOL_USE_ID_META_KEY: &str = "claude_parent_tool_use_id";
/// The event metadata key an `Agent`/`Task` row carries: the opaque reference
/// its subagent's own reports name in [`CLAUDE_PARENT_TOOL_USE_ID_META_KEY`].
pub const CLAUDE_SUBAGENT_REF_META_KEY: &str = "claude_subagent_ref";
/// The Claude Code tool behind a row (`Agent`, `Bash`, `Monitor`, ...).
pub const CLAUDE_TOOL_NAME_META_KEY: &str = "claude_tool_name";
/// The subagent type of an `Agent`/`Task` row (`Explore`, a custom agent, ...).
pub const CLAUDE_SUBAGENT_TYPE_META_KEY: &str = "claude_subagent_type";
/// Tokens a finished subagent spent in total.
pub const CLAUDE_AGENT_TOTAL_TOKENS_META_KEY: &str = "claude_agent_total_tokens";
/// How long a finished subagent ran, in milliseconds.
pub const CLAUDE_AGENT_DURATION_MS_META_KEY: &str = "claude_agent_duration_ms";
/// How many tool calls a finished subagent made.
pub const CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY: &str = "claude_agent_tool_use_count";

/// The collaboration action of a row in an Agent's background task list: a
/// command, monitor or subagent the Agent runs in the background. Its
/// `agent_label` names the kind of work and its `summary` the work itself.
pub const BACKGROUND_TASK_COLLABORATION_ACTION: &str = "background_task";

/// The prefix of the provider correlation id of text and thinking a Claude
/// subagent wrote. The rest is `<subagent ref>:<message id>`; see
/// [`claude_subagent_message_correlation_id`].
pub const CLAUDE_SUBAGENT_MESSAGE_PREFIX: &str = "claude-subagent:";

/// The provider correlation id of one subagent message: the subagent's opaque
/// reference first, so [`TimelineItem::subagent_parent_ref`] can read it back,
/// then the provider's message id when it sent one.
pub fn claude_subagent_message_correlation_id(
    subagent_ref: &str,
    message_id: Option<&str>,
) -> String {
    format!(
        "{CLAUDE_SUBAGENT_MESSAGE_PREFIX}{subagent_ref}:{}",
        message_id.unwrap_or("text")
    )
}

/// Event metadata a collapsed (summary-depth) row still carries: the keys that
/// say where the row belongs, what a collapsed subagent card states, and the
/// short human-readable intent description a collapsed command row displays
/// instead of its raw shell command line. Every value is a short label or a
/// number (already bounded to [`RAW_EVENT_SUMMARY_LIMIT`] bytes).
const SUMMARY_META_KEYS: [&str; 11] = [
    CLAUDE_PARENT_TOOL_USE_ID_META_KEY,
    CLAUDE_SUBAGENT_REF_META_KEY,
    CLAUDE_TOOL_NAME_META_KEY,
    CLAUDE_SUBAGENT_TYPE_META_KEY,
    CLAUDE_AGENT_TOTAL_TOKENS_META_KEY,
    CLAUDE_AGENT_DURATION_MS_META_KEY,
    CLAUDE_AGENT_TOOL_USE_COUNT_META_KEY,
    "description",
    "tool_summary",
    "tool_action",
    "prompt",
];

const RAW_EVENT_TEXT_LIMIT: usize = 4_096;
const RAW_EVENT_SUMMARY_LIMIT: usize = 512;
const RAW_EVENT_ITEM_LIMIT: usize = 16;
const RAW_EVENT_KEY_LIMIT: usize = 64;
const RAW_EVENT_URI_LIMIT: usize = 1_024;
/// Maximum serialized byte length for inline media `data` or `data:` `uri` on
/// an [`AgentEventContentBlock`] (~10 MiB raw binary -> ~13.34 MiB base64 plus
/// data-URI prefix, safely under the 16 MiB Relay frame ceiling).
pub const RAW_EVENT_MEDIA_DATA_LIMIT: usize = 14 * 1024 * 1024;
const RAW_EVENT_TRUNCATION_SUFFIX: &str = "...(truncated)";

fn bounded_event_bytes(value: &str, limit: usize) -> (String, bool) {
    if value.len() <= limit {
        return (value.to_string(), false);
    }
    let suffix = RAW_EVENT_TRUNCATION_SUFFIX;
    let mut end = limit.saturating_sub(suffix.len()).min(value.len());
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}{suffix}", &value[..end]), true)
}

fn bounded_text(value: impl Into<String>, limit: usize) -> (String, bool) {
    let value = value.into();
    let value = value.trim();
    bounded_event_bytes(value, limit)
}

fn bounded_event_value(value: impl Into<String>, limit: usize) -> (String, bool) {
    let value = value.into();
    if value.ends_with(RAW_EVENT_TRUNCATION_SUFFIX) {
        let (value, _) = bounded_event_bytes(value.trim(), limit);
        return (value, true);
    }
    bounded_text(value, limit)
}

fn bounded_event_output_value(value: impl Into<String>, limit: usize) -> (String, bool) {
    let value = value.into();
    if value.ends_with(RAW_EVENT_TRUNCATION_SUFFIX) {
        let (value, _) = bounded_event_bytes(&value, limit);
        return (value, true);
    }
    bounded_event_bytes(&value, limit)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentEventRawOutputMode {
    Snapshot,
    Append,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventRawOutput {
    pub mode: AgentEventRawOutputMode,
    pub text: String,
    #[serde(skip)]
    sanitized: bool,
}

impl fmt::Debug for AgentEventRawOutput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentEventRawOutput")
            .field("mode", &self.mode)
            .field("text", &"<redacted>")
            .finish()
    }
}

impl AgentEventRawOutput {
    pub fn new(mode: AgentEventRawOutputMode, text: impl Into<String>) -> (Self, bool) {
        let (text, truncated) = bounded_event_output_value(text, RAW_EVENT_TEXT_LIMIT);
        (
            Self {
                mode,
                text,
                sanitized: truncated,
            },
            truncated,
        )
    }
}

impl<'de> Deserialize<'de> for AgentEventRawOutput {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            mode: AgentEventRawOutputMode,
            text: String,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self::new(wire.mode, wire.text).0)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventContentBlock {
    pub block_type: String,
    pub summary: String,
    /// Optional MIME type for media content blocks (for example `"image/png"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Optional inline base64 payload (or `data:image/...` URI) for detail-depth
    /// media content blocks. Stripped by [`AgentEventRawExtension::into_summary`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// Optional URI reference for a media block (either `data:image/...` or a
    /// host-local path/URI before remote inlining).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(skip)]
    sanitized: bool,
}

impl fmt::Debug for AgentEventContentBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentEventContentBlock")
            .field("block_type", &self.block_type)
            .field("summary", &"<redacted>")
            .field("mime_type", &self.mime_type)
            .field("data_bytes", &self.data.as_ref().map(String::len))
            .field("has_uri", &self.uri.is_some())
            .finish()
    }
}

impl AgentEventContentBlock {
    pub fn new(block_type: impl Into<String>, summary: impl Into<String>) -> (Self, bool) {
        Self::new_with_media(block_type, summary, None, None, None)
    }

    pub fn new_with_media(
        block_type: impl Into<String>,
        summary: impl Into<String>,
        mime_type: Option<String>,
        data: Option<String>,
        uri: Option<String>,
    ) -> (Self, bool) {
        let (block_type, type_truncated) = bounded_event_value(block_type, RAW_EVENT_KEY_LIMIT);
        let (summary, summary_truncated) = bounded_event_value(summary, RAW_EVENT_SUMMARY_LIMIT);
        let (mime_type, mime_truncated) = match mime_type {
            Some(value) => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    (None, false)
                } else {
                    let (bounded, cut) = bounded_text(trimmed, RAW_EVENT_KEY_LIMIT);
                    (Some(bounded), cut)
                }
            }
            None => (None, false),
        };
        let (data, data_truncated) = match data {
            Some(value) => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    (None, false)
                } else if trimmed.len() > RAW_EVENT_MEDIA_DATA_LIMIT {
                    // Never slice base64 mid-stream: drop oversized media payloads cleanly.
                    (None, true)
                } else {
                    (Some(trimmed.to_string()), false)
                }
            }
            None => (None, false),
        };
        let (uri, uri_truncated) = match uri {
            Some(value) => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    (None, false)
                } else if is_data_uri(trimmed) {
                    if trimmed.len() > RAW_EVENT_MEDIA_DATA_LIMIT {
                        (None, true)
                    } else {
                        (Some(trimmed.to_string()), false)
                    }
                } else {
                    let (bounded, cut) = bounded_event_value(trimmed, RAW_EVENT_URI_LIMIT);
                    (Some(bounded), cut)
                }
            }
            None => (None, false),
        };
        let sanitized = type_truncated
            || summary_truncated
            || mime_truncated
            || data_truncated
            || uri_truncated;
        (
            Self {
                block_type,
                summary,
                mime_type,
                data,
                uri,
                sanitized,
            },
            sanitized,
        )
    }

    /// Creates a detail-depth image content block carrying base64 image data.
    pub fn image_base64(
        summary: impl Into<String>,
        mime_type: impl Into<String>,
        base64_data: impl Into<String>,
    ) -> (Self, bool) {
        Self::new_with_media(
            "image",
            summary,
            Some(mime_type.into()),
            Some(base64_data.into()),
            None,
        )
    }

    /// Whether this content block represents an image block.
    pub fn is_image_block(&self) -> bool {
        self.block_type.eq_ignore_ascii_case("image")
            || self
                .mime_type
                .as_deref()
                .is_some_and(|mime| has_ascii_prefix_ignore_case(mime.trim(), b"image/"))
            || self.data.as_deref().is_some_and(is_data_image_uri)
            || self.uri.as_deref().is_some_and(is_data_image_uri)
    }

    /// Whether this image block already carries inline renderable image bytes
    /// (raw base64 in `data` or a `data:image/...` URI in `data`/`uri`).
    pub fn has_inline_image_payload(&self) -> bool {
        if !self.is_image_block() {
            return false;
        }
        if let Some(data) = self
            .data
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            if is_data_uri(data) {
                return is_data_image_uri(data)
                    && data
                        .split_once(',')
                        .is_some_and(|(_, payload)| !payload.trim().is_empty());
            }
            return true;
        }
        self.uri.as_deref().map(str::trim).is_some_and(|uri| {
            is_data_image_uri(uri)
                && uri
                    .split_once(',')
                    .is_some_and(|(_, payload)| !payload.trim().is_empty())
        })
    }

    /// Estimated decoded raw bytes held by inline media fields on this block.
    pub fn estimated_inline_media_raw_bytes(&self) -> u64 {
        let data_bytes = self
            .data
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map_or(0, |value| ((value.len() as u64) * 3) / 4);
        let uri_bytes = self
            .uri
            .as_deref()
            .map(str::trim)
            .filter(|value| is_data_uri(value))
            .map_or(0, |value| ((value.len() as u64) * 3) / 4);
        data_bytes.saturating_add(uri_bytes)
    }
}

impl<'de> Deserialize<'de> for AgentEventContentBlock {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            block_type: String,
            #[serde(default)]
            summary: String,
            #[serde(default, alias = "mime_type")]
            mime_type: Option<String>,
            #[serde(default)]
            data: Option<String>,
            #[serde(default)]
            uri: Option<String>,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self::new_with_media(
            wire.block_type,
            wire.summary,
            wire.mime_type,
            wire.data,
            wire.uri,
        )
        .0)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventLocation {
    pub uri: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    #[serde(skip)]
    sanitized: bool,
}

impl fmt::Debug for AgentEventLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentEventLocation")
            .field("uri", &"<redacted>")
            .field("line", &self.line)
            .field("column", &self.column)
            .finish()
    }
}

impl AgentEventLocation {
    pub fn new(uri: impl Into<String>, line: Option<u32>, column: Option<u32>) -> (Self, bool) {
        let (uri, truncated) = bounded_event_value(uri, RAW_EVENT_URI_LIMIT);
        (
            Self {
                uri,
                line,
                column,
                sanitized: truncated,
            },
            truncated,
        )
    }
}

impl<'de> Deserialize<'de> for AgentEventLocation {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            uri: String,
            line: Option<u32>,
            column: Option<u32>,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self::new(wire.uri, wire.line, wire.column).0)
    }
}

/// The most text one field of an [`AgentEventFullDetail`] keeps.
///
/// Large enough for a long build log, a big file write or a subagent's whole
/// report; small enough that one opened activity cannot exhaust a reader.
pub const FULL_DETAIL_TEXT_LIMIT: usize = 1024 * 1024;
/// The most diffs one [`AgentEventFullDetail`] keeps.
const FULL_DETAIL_DIFF_LIMIT: usize = 64;
/// The most text one [`AgentEventFullDetail`] keeps in all.
///
/// Each field is bounded on its own, but 64 diffs of two sides each would
/// still add up to more than one stored row, one detail read or one remote
/// answer should carry. The texts come first; diffs past the budget go.
pub const FULL_DETAIL_TOTAL_LIMIT: usize = 8 * 1024 * 1024;

/// One file change an Agent reported for a tool call.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventFileDiff {
    pub path: String,
    /// `None` for a file the tool created.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    pub new_text: String,
}

impl fmt::Debug for AgentEventFileDiff {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentEventFileDiff")
            .field("path", &"<redacted>")
            .field("has_old_text", &self.old_text.is_some())
            .finish()
    }
}

impl AgentEventFileDiff {
    pub fn new(
        path: impl Into<String>,
        old_text: Option<String>,
        new_text: impl Into<String>,
    ) -> (Self, bool) {
        let (path, path_truncated) = bounded_event_value(path, RAW_EVENT_URI_LIMIT);
        let (old_text, old_truncated) = old_text
            .map(|text| bounded_event_output_value(text, FULL_DETAIL_TEXT_LIMIT))
            .map_or((None, false), |(text, truncated)| (Some(text), truncated));
        let (new_text, new_truncated) =
            bounded_event_output_value(new_text, FULL_DETAIL_TEXT_LIMIT);
        (
            Self {
                path,
                old_text,
                new_text,
            },
            path_truncated || old_truncated || new_truncated,
        )
    }
}

impl AgentEventFileDiff {
    /// Bytes of text held.
    pub fn text_bytes(&self) -> usize {
        self.path.len() + self.old_text.as_ref().map_or(0, String::len) + self.new_text.len()
    }
}

impl<'de> Deserialize<'de> for AgentEventFileDiff {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            path: String,
            #[serde(default)]
            old_text: Option<String>,
            new_text: String,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self::new(wire.path, wire.old_text, wire.new_text).0)
    }
}

/// A tool call's input, output and file changes, past the row's own cut.
///
/// Every field is bounded by [`FULL_DETAIL_TEXT_LIMIT`]; `truncated` says a
/// field was still longer than that.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventFullDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_output: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<AgentEventFileDiff>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl fmt::Debug for AgentEventFullDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentEventFullDetail")
            .field("raw_input_bytes", &self.raw_input.as_ref().map(String::len))
            .field(
                "raw_output_bytes",
                &self.raw_output.as_ref().map(String::len),
            )
            .field(
                "display_output_bytes",
                &self.display_output.as_ref().map(String::len),
            )
            .field("diff_count", &self.diffs.len())
            .field("truncated", &self.truncated)
            .finish()
    }
}

impl AgentEventFullDetail {
    /// Builds a bounded detail. Empty texts are dropped.
    pub fn new(
        raw_input: Option<String>,
        raw_output: Option<String>,
        display_output: Option<String>,
        diffs: Vec<AgentEventFileDiff>,
        already_truncated: bool,
    ) -> Self {
        let mut truncated = already_truncated || diffs.len() > FULL_DETAIL_DIFF_LIMIT;
        let mut bound = |text: Option<String>| {
            text.filter(|text| !text.trim().is_empty()).map(|text| {
                let (text, cut) = bounded_event_output_value(text, FULL_DETAIL_TEXT_LIMIT);
                truncated |= cut;
                text
            })
        };
        let raw_input = bound(raw_input);
        let raw_output = bound(raw_output);
        let display_output = bound(display_output);
        let diffs = diffs.into_iter().take(FULL_DETAIL_DIFF_LIMIT).collect();
        let mut detail = Self {
            raw_input,
            raw_output,
            display_output,
            diffs,
            truncated,
        };
        detail.keep_within_total_limit();
        detail
    }

    /// Drops the diffs that would take the detail past
    /// [`FULL_DETAIL_TOTAL_LIMIT`].
    fn keep_within_total_limit(&mut self) {
        let texts = self.raw_input.as_ref().map_or(0, String::len)
            + self.raw_output.as_ref().map_or(0, String::len)
            + self.display_output.as_ref().map_or(0, String::len);
        let mut budget = FULL_DETAIL_TOTAL_LIMIT.saturating_sub(texts);
        let kept = self
            .diffs
            .iter()
            .take_while(|diff| {
                let bytes = diff.text_bytes();
                let fits = bytes <= budget;
                budget = budget.saturating_sub(bytes);
                fits
            })
            .count();
        if kept < self.diffs.len() {
            self.diffs.truncate(kept);
            self.truncated = true;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.raw_input.is_none()
            && self.raw_output.is_none()
            && self.display_output.is_none()
            && self.diffs.is_empty()
    }

    /// Folds a newer detail of the same tool call over this one.
    ///
    /// A late update can bring only the diffs, or only the output; what it
    /// leaves out is what the earlier update said.
    pub fn merge(&mut self, newer: AgentEventFullDetail) {
        if newer.raw_input.is_some() {
            self.raw_input = newer.raw_input;
        }
        if newer.raw_output.is_some() {
            self.raw_output = newer.raw_output;
        }
        if newer.display_output.is_some() {
            self.display_output = newer.display_output;
        }
        if !newer.diffs.is_empty() {
            self.diffs = newer.diffs;
        }
        self.truncated |= newer.truncated;
        // Each side was within the limit; their fields together may not be.
        self.keep_within_total_limit();
    }

    /// Bytes of text held, for memory accounting.
    pub fn text_bytes(&self) -> usize {
        self.raw_input.as_ref().map_or(0, String::len)
            + self.raw_output.as_ref().map_or(0, String::len)
            + self.display_output.as_ref().map_or(0, String::len)
            + self
                .diffs
                .iter()
                .map(AgentEventFileDiff::text_bytes)
                .sum::<usize>()
    }
}

impl<'de> Deserialize<'de> for AgentEventFullDetail {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            #[serde(default)]
            raw_input: Option<String>,
            #[serde(default)]
            raw_output: Option<String>,
            #[serde(default)]
            display_output: Option<String>,
            #[serde(default)]
            diffs: Vec<AgentEventFileDiff>,
            #[serde(default)]
            truncated: bool,
        }
        let wire = Wire::deserialize(deserializer)?;
        Ok(Self::new(
            wire.raw_input,
            wire.raw_output,
            wire.display_output,
            wire.diffs,
            wire.truncated,
        ))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventRawExtension {
    pub schema_version: u16,
    pub content_blocks: Vec<AgentEventContentBlock>,
    pub raw_input: Option<String>,
    pub raw_output: Option<AgentEventRawOutput>,
    pub locations: Vec<AgentEventLocation>,
    pub meta: BTreeMap<String, String>,
    pub truncated: bool,
    /// The tool's result as its Agent renders it for a reader, bounded like
    /// `raw_output`.
    ///
    /// `raw_output` is what the model was given, which can carry text meant
    /// only for the model; an Agent that also sends a display rendering of
    /// the result sets this, and readers prefer it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_output: Option<String>,
    /// The tool's full input, output and diffs, kept beside the timeline row.
    ///
    /// The row's own text is cut to a few kilobytes so pages and live events
    /// stay small. When a tool says more than that, the event carries the full
    /// text here; storage moves it to its own table and leaves
    /// [`Self::has_full_detail`] on the row. A reader that opens the activity
    /// asks for it back ([`crate::FetchTimelineItemRequest::include_full_detail`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_detail: Option<Box<AgentEventFullDetail>>,
    /// Storage holds a [`AgentEventFullDetail`] for this row.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_full_detail: bool,
}

impl fmt::Debug for AgentEventRawExtension {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentEventRawExtension")
            .field("schema_version", &self.schema_version)
            .field("content_block_count", &self.content_blocks.len())
            .field("has_raw_input", &self.raw_input.is_some())
            .field(
                "raw_output_mode",
                &self.raw_output.as_ref().map(|value| value.mode),
            )
            .field("location_count", &self.locations.len())
            .field("meta_keys", &self.meta.keys().collect::<Vec<_>>())
            .field("truncated", &self.truncated)
            .field("has_display_output", &self.display_output.is_some())
            .field("full_detail", &self.full_detail)
            .field("has_full_detail", &self.has_full_detail)
            .finish()
    }
}

impl AgentEventRawExtension {
    /// The most text one input or output field of a row keeps. Longer text is
    /// cut here and kept whole in an [`AgentEventFullDetail`].
    pub const ROW_TEXT_LIMIT: usize = RAW_EVENT_TEXT_LIMIT;

    pub fn bounded_text(value: impl Into<String>) -> String {
        bounded_event_value(value, RAW_EVENT_TEXT_LIMIT).0
    }

    /// Whether this extension holds anything only an opened activity renders.
    pub fn carries_tool_detail(&self) -> bool {
        !self.content_blocks.is_empty()
            || self.raw_output.is_some()
            || self.display_output.is_some()
            || self.full_detail.is_some()
            || self.has_full_detail
            || self
                .meta
                .keys()
                .any(|key| !SUMMARY_META_KEYS.contains(&key.as_str()))
    }

    /// Keeps the invocation and its locations, drops the opened-activity parts.
    ///
    /// `raw_input` and `locations` are what a collapsed activity row uses to
    /// name its action and target; `content_blocks`, `raw_output`, and `meta`
    /// are only read after a reader expands the activity. The metadata in
    /// [`SUMMARY_META_KEYS`] is kept: it places the row, not its detail.
    pub fn into_summary(mut self) -> Self {
        self.content_blocks.clear();
        self.raw_output = None;
        self.display_output = None;
        self.full_detail = None;
        self.meta
            .retain(|key, _| SUMMARY_META_KEYS.contains(&key.as_str()));
        self
    }

    /// Whether this extension holds, or storage keeps beside its row, a
    /// tool's full detail.
    pub fn carries_full_detail(&self) -> bool {
        self.full_detail.is_some() || self.has_full_detail
    }

    /// Storage keeps a full detail for this row that the extension does not
    /// hold: a reader that wants it has to ask for it.
    pub fn withholds_full_detail(&self) -> bool {
        self.has_full_detail && self.full_detail.is_none()
    }

    /// Drops the full detail and keeps the rest of the row.
    ///
    /// For a collaboration or todo update, whose collapsed row reads its
    /// bounded output and metadata, so only the unbounded text goes.
    pub fn without_full_detail(mut self) -> Self {
        self.full_detail = None;
        self
    }

    pub fn new(
        content_blocks: Vec<AgentEventContentBlock>,
        raw_input: Option<String>,
        raw_output: Option<AgentEventRawOutput>,
        locations: Vec<AgentEventLocation>,
        meta: BTreeMap<String, String>,
        already_truncated: bool,
    ) -> Self {
        let mut truncated = already_truncated;
        truncated |= content_blocks.len() > RAW_EVENT_ITEM_LIMIT;
        truncated |= locations.len() > RAW_EVENT_ITEM_LIMIT;
        truncated |= meta.len() > RAW_EVENT_ITEM_LIMIT;
        truncated |= content_blocks.iter().any(|block| block.sanitized);
        truncated |= locations.iter().any(|location| location.sanitized);
        truncated |= raw_output.as_ref().is_some_and(|output| output.sanitized);
        let content_blocks = content_blocks
            .into_iter()
            .take(RAW_EVENT_ITEM_LIMIT)
            .collect::<Vec<_>>();
        let locations = locations
            .into_iter()
            .take(RAW_EVENT_ITEM_LIMIT)
            .collect::<Vec<_>>();
        let (raw_input, input_truncated) = raw_input
            .map(|value| bounded_event_value(value, RAW_EVENT_TEXT_LIMIT))
            .map_or((None, false), |(value, was_truncated)| {
                (Some(value), was_truncated)
            });
        truncated |= input_truncated;
        let mut bounded_meta = BTreeMap::new();
        for (key, value) in meta {
            let (key, key_truncated) = bounded_text(key, RAW_EVENT_KEY_LIMIT);
            let (value, value_truncated) = bounded_event_value(value, RAW_EVENT_SUMMARY_LIMIT);
            truncated |= key_truncated || value_truncated;
            if !key.is_empty() {
                bounded_meta.insert(key, value);
                if bounded_meta.len() == RAW_EVENT_ITEM_LIMIT {
                    break;
                }
            }
        }
        Self {
            schema_version: 1,
            content_blocks,
            raw_input,
            raw_output,
            locations,
            meta: bounded_meta,
            truncated,
            display_output: None,
            full_detail: None,
            has_full_detail: false,
        }
    }

    /// Sets the reader's rendering of the result, cut like `raw_output`.
    pub fn with_display_output(mut self, text: Option<String>) -> Self {
        self.display_output = text.filter(|text| !text.trim().is_empty()).map(|text| {
            let (text, truncated) = bounded_event_output_value(text, RAW_EVENT_TEXT_LIMIT);
            self.truncated |= truncated;
            text
        });
        self
    }

    /// Attaches the full text behind this row, when there is any.
    pub fn with_full_detail(mut self, detail: Option<AgentEventFullDetail>) -> Self {
        self.full_detail = detail.filter(|detail| !detail.is_empty()).map(Box::new);
        self
    }

    /// Moves the full detail out, leaving the marker that storage holds it.
    pub fn take_full_detail(&mut self) -> Option<AgentEventFullDetail> {
        let detail = self.full_detail.take().map(|detail| *detail)?;
        self.has_full_detail = true;
        Some(detail)
    }

    /// The tool's input, in full when the full detail is loaded.
    pub fn full_raw_input(&self) -> Option<&str> {
        self.full_detail
            .as_ref()
            .and_then(|detail| detail.raw_input.as_deref())
            .or(self.raw_input.as_deref())
    }

    /// The text a reader sees as the tool's result.
    ///
    /// The Agent's display rendering wins over the model-facing output, and
    /// the full text over the row's cut one.
    pub fn reader_output(&self) -> Option<&str> {
        let full = self.full_detail.as_deref();
        full.and_then(|detail| detail.display_output.as_deref())
            .or(self.display_output.as_deref())
            .or_else(|| full.and_then(|detail| detail.raw_output.as_deref()))
            .or(self.raw_output.as_ref().map(|output| output.text.as_str()))
    }

    /// The file changes the Agent reported for this tool, when loaded.
    pub fn full_diffs(&self) -> &[AgentEventFileDiff] {
        self.full_detail
            .as_ref()
            .map_or(&[], |detail| detail.diffs.as_slice())
    }

    pub fn is_empty(&self) -> bool {
        !self.truncated
            && self.display_output.is_none()
            && self.full_detail.is_none()
            && !self.has_full_detail
            && self.content_blocks.is_empty()
            && self.raw_input.is_none()
            && self.raw_output.is_none()
            && self.locations.is_empty()
            && self.meta.is_empty()
    }
}

impl<'de> Deserialize<'de> for AgentEventRawExtension {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            schema_version: u16,
            #[serde(default)]
            content_blocks: Vec<AgentEventContentBlock>,
            raw_input: Option<String>,
            raw_output: Option<AgentEventRawOutput>,
            #[serde(default)]
            locations: Vec<AgentEventLocation>,
            #[serde(default)]
            meta: BTreeMap<String, String>,
            #[serde(default)]
            truncated: bool,
            #[serde(default)]
            display_output: Option<String>,
            #[serde(default)]
            full_detail: Option<AgentEventFullDetail>,
            #[serde(default)]
            has_full_detail: bool,
        }
        let wire = Wire::deserialize(deserializer)?;
        if wire.schema_version != 1 {
            return Err(serde::de::Error::custom(
                "unsupported agent event raw extension schema version",
            ));
        }
        let mut extension = Self::new(
            wire.content_blocks,
            wire.raw_input,
            wire.raw_output,
            wire.locations,
            wire.meta,
            wire.truncated,
        )
        .with_display_output(wire.display_output)
        .with_full_detail(wire.full_detail);
        extension.has_full_detail = wire.has_full_detail;
        Ok(extension)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchPayload {
    pub query: String,
    pub status: ToolCallStatus,
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoUpdatePayload {
    pub title: String,
    pub items: Vec<PlanStepPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollaborationPayload {
    pub action: String,
    pub status: ToolCallStatus,
    pub summary: String,
    pub agent_label: Option<String>,
    /// Present only for a product-managed child Agent session. Provider-native
    /// collaboration events intentionally leave these fields absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation_id: Option<crate::AgentDelegationId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<crate::VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenerationPayload {
    pub status: ToolCallStatus,
    pub summary: String,
    pub mime_type: Option<String>,
    pub image_reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_extension: Option<AgentEventRawExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitNoticePayload {
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemNoticeLevel {
    Info,
    Warning,
    Error,
}

/// The notice a session appends as it is created, before it can answer.
///
/// The wording lives here rather than at the one call site so the client that
/// leaves the notice out of its conversation reads the same string the runtime
/// writes — see [`is_runtime_startup_message`].
pub const SESSION_INITIALIZING_NOTICE: &str = "Agent session is initializing";

/// What every turn-startup notice opens with, and what every one ends with.
///
/// The predicate and the builder share these, so a rewording cannot leave one
/// of them behind.
const TURN_STARTUP_HEAD: &str = "Starting ";
const TURN_STARTUP_TAIL: &str = "waiting for first response...";

/// The notice a turn appends as it starts its provider runtime.
///
/// `provider_label` names the runtime, and `resource_summary` is what it
/// prepares the context from, when there is anything to name.
pub fn turn_startup_notice(provider_label: &str, resource_summary: Option<&str>) -> String {
    let context = match resource_summary {
        Some(summary) => format!("preparing context with {summary}; "),
        None => String::new(),
    };
    format!("{TURN_STARTUP_HEAD}{provider_label} agent runtime; {context}{TURN_STARTUP_TAIL}")
}

/// Whether a system notice announces that the runtime is starting up.
///
/// A session writes [`SESSION_INITIALIZING_NOTICE`] as it is created, and
/// [`turn_startup_notice`] at the top of each turn. Both say that work is under
/// way; neither holds a word the Agent said. A client that draws the
/// conversation can leave them to its own progress line, and a client that
/// counts the reader's turns must not count one of them as a turn.
pub fn is_runtime_startup_message(message: &str) -> bool {
    let message = message.trim();
    message == SESSION_INITIALIZING_NOTICE
        || (message.starts_with(TURN_STARTUP_HEAD) && message.ends_with(TURN_STARTUP_TAIL))
}

/// Correlation-id prefix carried by the system notice that opens a turn the
/// Agent started on its own without a new user prompt.
pub const AGENT_INITIATED_TURN_CORRELATION_PREFIX: &str = "vibex:agent-initiated-turn:";

/// Whether a timeline item is the system notice that opens an Agent-initiated
/// turn.
pub fn is_agent_initiated_turn_notice(item: &TimelineItem) -> bool {
    item.kind == TimelineItemKind::SystemNotice
        && item
            .provider_correlation_id
            .as_deref()
            .is_some_and(|id| id.starts_with(AGENT_INITIATED_TURN_CORRELATION_PREFIX))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemNoticePayload {
    pub level: SystemNoticeLevel,
    pub message: String,
}

impl SystemNoticePayload {
    /// Returns whether this notice announces the runtime's own startup.
    pub fn is_runtime_startup(&self) -> bool {
        is_runtime_startup_message(&self.message)
    }

    /// Returns whether this notice records a provider-neutral context compaction.
    ///
    /// ACP currently surfaces compaction as a bounded system notice rather than
    /// a dedicated wire event, so adapters normalize the common notice wording
    /// here before consumers project it into metrics or UI.
    pub fn is_context_compaction(&self) -> bool {
        let normalized = self
            .message
            .trim()
            .trim_start_matches(['*', '-'])
            .trim()
            .trim_end_matches(['.', ':'])
            .trim();
        normalized.eq_ignore_ascii_case("context compacted")
            || normalized.eq_ignore_ascii_case("context window compacted")
            || normalized.eq_ignore_ascii_case("context compaction")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineErrorPayload {
    pub code: String,
    pub message: String,
    pub recoverable: bool,
}

/// Provider-neutral description of an automatic retry performed inside an
/// Agent turn. ACP has no standard retry notification, so adapters normalize
/// their native extensions and progress text into this payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryKind {
    ModelRequest,
    StreamReconnect,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryPhase {
    Started,
    Recovered,
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRetryPayload {
    pub kind: RetryKind,
    pub phase: RetryPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum TimelinePayload {
    UserMessage(UserMessagePayload),
    AgentMessageDelta(AgentMessageDeltaPayload),
    AgentMessage(AgentMessagePayload),
    Reasoning(ReasoningPayload),
    Plan(PlanPayload),
    Goal(crate::goal::GoalPayload),
    ToolCall(ToolCallPayload),
    Command(CommandPayload),
    FileOperation(FileOperationPayload),
    WebSearch(WebSearchPayload),
    TodoUpdate(TodoUpdatePayload),
    Collaboration(CollaborationPayload),
    ImageGeneration(ImageGenerationPayload),
    GitNotice(GitNoticePayload),
    SystemNotice(SystemNoticePayload),
    PermissionRequest(PermissionRequest),
    PermissionResolution(PermissionResolution),
    ElicitationRequest(ElicitationRequest),
    ElicitationResolution(ElicitationResolution),
    UiSurface(UiSurfacePayload),
    UiSurfaceAction(UiSurfaceActionPayload),
    Retry(AgentRetryPayload),
    Error(TimelineErrorPayload),
}

impl TimelinePayload {
    pub const fn kind(&self) -> TimelineItemKind {
        match self {
            Self::UserMessage(_) => TimelineItemKind::UserMessage,
            Self::AgentMessageDelta(_) => TimelineItemKind::AgentMessageDelta,
            Self::AgentMessage(_) => TimelineItemKind::AgentMessage,
            Self::Reasoning(_) => TimelineItemKind::Reasoning,
            Self::Plan(_) => TimelineItemKind::Plan,
            Self::Goal(_) => TimelineItemKind::Goal,
            Self::ToolCall(_) => TimelineItemKind::ToolCall,
            Self::Command(_) => TimelineItemKind::Command,
            Self::FileOperation(_) => TimelineItemKind::FileOperation,
            Self::WebSearch(_) => TimelineItemKind::WebSearch,
            Self::TodoUpdate(_) => TimelineItemKind::TodoUpdate,
            Self::Collaboration(_) => TimelineItemKind::Collaboration,
            Self::ImageGeneration(_) => TimelineItemKind::ImageGeneration,
            Self::GitNotice(_) => TimelineItemKind::GitNotice,
            Self::SystemNotice(_) => TimelineItemKind::SystemNotice,
            Self::PermissionRequest(_) => TimelineItemKind::PermissionRequest,
            Self::PermissionResolution(_) => TimelineItemKind::PermissionResolution,
            Self::ElicitationRequest(_) => TimelineItemKind::ElicitationRequest,
            Self::ElicitationResolution(_) => TimelineItemKind::ElicitationResolution,
            Self::UiSurface(_) => TimelineItemKind::UiSurface,
            Self::UiSurfaceAction(_) => TimelineItemKind::UiSurfaceAction,
            Self::Retry(_) => TimelineItemKind::Retry,
            Self::Error(_) => TimelineItemKind::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    pub id: TimelineItemId,
    pub session_id: VibexSessionId,
    pub sequence: i64,
    pub timestamp_ms: i64,
    pub source: TimelineSource,
    pub kind: TimelineItemKind,
    pub correlation_id: Option<CorrelationId>,
    pub provider_correlation_id: Option<String>,
    pub redaction_state: TimelineRedactionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_attribution: Option<TurnExecutionAttributionView>,
    /// Which depth `payload` was read at. A `Summary` item still renders the
    /// whole conversation; only its tool detail is missing, and a reader that
    /// opens that detail fetches the same item at `Detail` depth.
    #[serde(default)]
    pub payload_depth: TimelinePayloadDepth,
    pub payload: TimelinePayload,
}

impl TimelineItemKind {
    /// The kinds whose items can repeat as updates of one operation.
    ///
    /// A provider narrates an operation as a run of items — a tool call
    /// streams its growing input, a search its results — where each update is
    /// its own item and only the newest one describes the operation. These are
    /// the kinds that fold; every other kind is a single event that stands on
    /// its own.
    pub const FOLDABLE_REPEATED_UPDATES: [Self; 7] = [
        Self::ToolCall,
        Self::Command,
        Self::FileOperation,
        Self::WebSearch,
        Self::TodoUpdate,
        Self::Collaboration,
        Self::ImageGeneration,
    ];

    /// Whether items of this kind can repeat as updates of one operation.
    pub const fn folds_repeated_updates(self) -> bool {
        matches!(
            self,
            Self::ToolCall
                | Self::Command
                | Self::FileOperation
                | Self::WebSearch
                | Self::TodoUpdate
                | Self::Collaboration
                | Self::ImageGeneration
        )
    }
}

impl TimelineItem {
    /// The identity that makes repeated updates of one operation one row.
    ///
    /// The projection folds a turn's updates of one operation into a single
    /// row, and the durable timeline can collapse them for exactly the same
    /// reason: they are one operation, and only the newest item describes it.
    /// Both sides read this function, so what a reader sees and what is kept
    /// on disk cannot drift apart — a key added here is folded by both, and a
    /// kind missing from it is folded by neither.
    ///
    /// `None` means the item is not a repeated update; it is its own row.
    pub fn process_compaction_key(&self) -> Option<String> {
        if !self.kind.folds_repeated_updates() {
            return None;
        }
        match &self.payload {
            TimelinePayload::ToolCall(tool) => Some(format!("tool:{}", tool.tool_call_id)),
            TimelinePayload::Command(command) => Some(format!(
                "command:{}:{}",
                command.cwd.as_deref().unwrap_or_default(),
                command.command
            )),
            TimelinePayload::FileOperation(operation) => {
                Some(format!("file:{:?}:{}", operation.operation, operation.path))
            }
            TimelinePayload::WebSearch(search) => Some(format!("web:{}", search.query)),
            TimelinePayload::TodoUpdate(todo) => Some(format!("todo:{}", todo.title)),
            TimelinePayload::Collaboration(collaboration) => Some(format!(
                "collaboration:{}",
                self.provider_correlation_id
                    .clone()
                    .unwrap_or_else(|| format!(
                        "{}:{}",
                        collaboration.action,
                        collaboration.agent_label.as_deref().unwrap_or_default()
                    ))
            )),
            TimelinePayload::ImageGeneration(_) => Some(format!(
                "image:{}",
                self.provider_correlation_id
                    .as_deref()
                    .unwrap_or(self.id.as_str())
            )),
            _ => None,
        }
    }
}

impl TimelineItem {
    /// The bounded event metadata of a tool-like payload, if it has any.
    fn event_meta(&self) -> Option<&BTreeMap<String, String>> {
        let extension = match &self.payload {
            TimelinePayload::ToolCall(tool) => tool.raw_extension.as_ref(),
            TimelinePayload::Command(command) => command.raw_extension.as_ref(),
            TimelinePayload::FileOperation(file) => file.raw_extension.as_ref(),
            TimelinePayload::WebSearch(search) => search.raw_extension.as_ref(),
            TimelinePayload::TodoUpdate(todo) => todo.raw_extension.as_ref(),
            TimelinePayload::Collaboration(collaboration) => collaboration.raw_extension.as_ref(),
            TimelinePayload::ImageGeneration(image) => image.raw_extension.as_ref(),
            _ => None,
        }?;
        Some(&extension.meta)
    }

    /// The Claude Code subagent this item came from, as an opaque reference.
    ///
    /// Tool rows name it in their metadata; text and thinking in their
    /// provider correlation id. `None` for the main conversation and for every
    /// Agent that does not report subagents.
    pub fn subagent_parent_ref(&self) -> Option<&str> {
        match &self.payload {
            TimelinePayload::AgentMessageDelta(_)
            | TimelinePayload::AgentMessage(_)
            | TimelinePayload::Reasoning(_) => self
                .provider_correlation_id
                .as_deref()?
                .strip_prefix(CLAUDE_SUBAGENT_MESSAGE_PREFIX)?
                .split_once(':')
                .map(|(subagent_ref, _)| subagent_ref)
                .filter(|subagent_ref| !subagent_ref.is_empty()),
            _ => self
                .event_meta()?
                .get(CLAUDE_PARENT_TOOL_USE_ID_META_KEY)
                .map(String::as_str)
                .filter(|value| !value.is_empty()),
        }
    }

    /// The reference this item's own subagent goes by, when the item is the
    /// `Agent`/`Task` call that launched one.
    pub fn subagent_ref(&self) -> Option<&str> {
        self.event_meta()?
            .get(CLAUDE_SUBAGENT_REF_META_KEY)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    /// One bounded metadata value of a tool-like payload.
    pub fn event_meta_value(&self, key: &str) -> Option<&str> {
        self.event_meta()?.get(key).map(String::as_str)
    }

    /// Whether this item already carries its complete payload.
    pub fn has_complete_payload(&self) -> bool {
        self.payload_depth == TimelinePayloadDepth::Detail
    }

    /// Marks an item whose full tool detail storage keeps beside it, and that
    /// does not hold it, as a summary.
    ///
    /// Storage hands out such a row with its bounded text only. Saying it is
    /// complete would keep every reader from asking for the full output and
    /// diffs behind it, live or after a reload alike.
    pub fn mark_withheld_full_detail(&mut self) {
        if self.payload.withholds_full_detail() {
            self.payload_depth = TimelinePayloadDepth::Summary;
        }
    }

    /// Drops the unbounded tool detail, keeping every conversation field.
    ///
    /// Returns `self` unchanged when the payload carries no such detail, so a
    /// page of ordinary messages is not rewritten item by item.
    pub fn into_summary(mut self) -> Self {
        if self.payload_depth == TimelinePayloadDepth::Summary {
            // A row whose full detail storage keeps aside reads as a summary
            // straight out of storage, with its row text still on it.
            if self.payload.carries_tool_detail() {
                self.payload = self.payload.into_summary();
            }
            return self;
        }
        if !self.payload.carries_tool_detail() {
            // Nothing was withheld, so the payload is already complete. Saying
            // otherwise would make a reader ask for detail that does not
            // exist, and would hide an activity that genuinely has nothing to
            // open behind a promise of more.
            self.payload_depth = TimelinePayloadDepth::Detail;
            return self;
        }
        self.payload = self.payload.into_summary();
        self.payload_depth = TimelinePayloadDepth::Summary;
        self
    }

    /// A summary for a client that pays for every byte on the wire or does not
    /// share the host's filesystem.
    ///
    /// The ordinary summary keeps a user message's inline `data:` attachment
    /// and host-local `file://` picture paths because the local desktop reads
    /// them straight from the item. A remote client (SSH, LAN, Relay, phone)
    /// would either download megabytes on every timeline window or fail to open
    /// a path that only exists on the host, so the remote read replaces both
    /// with a bounded marker. Opening or hydrating the item calls the detail
    /// read, which carries the picture bytes as a `data:` URL.
    pub fn into_remote_summary(self) -> Self {
        let mut item = self.into_summary();
        let mut stripped = false;
        if let TimelinePayload::UserMessage(message) = &mut item.payload {
            for (index, attachment) in message.attachments.iter_mut().enumerate() {
                let is_inline_data =
                    attachment.uri.as_deref().map(str::trim).is_some_and(|uri| {
                        uri.len() >= 5 && uri[..5].eq_ignore_ascii_case("data:")
                    });
                if is_inline_data {
                    attachment.uri = Some(format!("{INLINE_ATTACHMENT_URI_PREFIX}{index}"));
                    stripped = true;
                } else if let Some(inferred_mime) = host_local_image_attachment_mime(attachment)
                    .or_else(|| host_local_pasted_text_attachment_mime(attachment))
                {
                    attachment.uri = Some(format!("{INLINE_ATTACHMENT_URI_PREFIX}{index}"));
                    if attachment
                        .mime_type
                        .as_deref()
                        .is_none_or(|value| value.trim().is_empty())
                    {
                        attachment.mime_type = Some(inferred_mime);
                    }
                    stripped = true;
                }
            }
        }
        if stripped {
            item.payload_depth = TimelinePayloadDepth::Summary;
        }
        item
    }
}

/// The URI a summary read puts in place of an inline `data:` or host-local
/// image attachment.
///
/// The bytes stay on the authoritative host; a summary page only names the
/// attachment and its position, so a remote client that wants the picture asks
/// for that one detail item instead of downloading bytes on every timeline
/// window or trying to read a host-local path from its own disk.
pub const INLINE_ATTACHMENT_URI_PREFIX: &str = "vibex-inline-attachment://";

fn has_ascii_prefix_ignore_case(value: &str, prefix: &[u8]) -> bool {
    value
        .as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Vendor MIME type identifying a collapsed pasted-text attachment.
pub const PASTED_TEXT_ATTACHMENT_MIME_TYPE: &str = "application/vnd.vibex.pasted-text";

/// Maximum raw UTF-8 byte length accepted for a collapsed pasted-text attachment (8 MiB).
pub const MAX_PASTED_TEXT_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;

/// Whether `mime` names a Vibex collapsed pasted-text attachment.
pub fn is_pasted_text_mime(mime: &str) -> bool {
    mime.trim()
        .eq_ignore_ascii_case(PASTED_TEXT_ATTACHMENT_MIME_TYPE)
}

/// Whether `uri` is an inline `data:` URI carrying a collapsed pasted-text attachment.
pub fn is_data_pasted_text_uri(uri: &str) -> bool {
    has_ascii_prefix_ignore_case(uri.trim(), b"data:application/vnd.vibex.pasted-text")
}

/// Whether `attachment` is a collapsed pasted-text placeholder block.
pub fn is_pasted_text_attachment(attachment: &MessageAttachment) -> bool {
    attachment
        .mime_type
        .as_deref()
        .is_some_and(is_pasted_text_mime)
        || attachment
            .uri
            .as_deref()
            .is_some_and(is_data_pasted_text_uri)
}

/// Decodes a `data:application/vnd.vibex.pasted-text;base64,...` URI into UTF-8 text.
pub fn decode_data_pasted_text_uri(uri: &str) -> Option<String> {
    use base64::Engine as _;

    let trimmed = uri.trim();
    if !is_data_pasted_text_uri(trimmed) {
        return None;
    }
    let (header, encoded) = trimmed.split_once(',')?;
    if !header
        .split(';')
        .skip(1)
        .any(|param| param.trim().eq_ignore_ascii_case("base64"))
    {
        return None;
    }
    // Reject obviously oversized base64 payloads before decoding.
    let estimated_max_encoded = (MAX_PASTED_TEXT_ATTACHMENT_BYTES / 3 + 2) * 4;
    if encoded.len() > estimated_max_encoded {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_PASTED_TEXT_ATTACHMENT_BYTES {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Returns the pasted-text MIME type when `attachment` references a host-local
/// pasted-text file (`file://...` or absolute path) that a remote client cannot
/// read directly from its own disk.
pub fn host_local_pasted_text_attachment_mime(attachment: &MessageAttachment) -> Option<String> {
    if !is_pasted_text_attachment(attachment) {
        return None;
    }
    let uri = attachment.uri.as_deref()?.trim();
    if uri.is_empty()
        || has_ascii_prefix_ignore_case(uri, b"data:")
        || has_ascii_prefix_ignore_case(uri, b"http://")
        || has_ascii_prefix_ignore_case(uri, b"https://")
        || uri.starts_with(crate::UI_SURFACE_QUOTE_URI_PREFIX)
        || uri.starts_with(INLINE_ATTACHMENT_URI_PREFIX)
    {
        return None;
    }
    let is_local = crate::local_path_string_from_file_uri(uri).is_some()
        || uri.starts_with('/')
        || uri.starts_with("\\\\")
        || {
            let bytes = uri.as_bytes();
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/')
        };
    is_local.then(|| PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string())
}

fn read_bounded_local_pasted_text(path: &std::path::Path) -> Option<String> {
    use std::io::Read as _;

    let max_bytes = MAX_PASTED_TEXT_ATTACHMENT_BYTES as u64;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(0x0004);
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return None;
    }
    let initial_cap = usize::try_from(meta.len().min(max_bytes).min(256 * 1024)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() > MAX_PASTED_TEXT_ATTACHMENT_BYTES {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads the full UTF-8 content carried by a collapsed pasted-text attachment
/// from either an inline `data:` URI or its local file path.
pub fn read_pasted_text_attachment_content(attachment: &MessageAttachment) -> Option<String> {
    if !is_pasted_text_attachment(attachment) {
        return None;
    }
    let uri = attachment.uri.as_deref()?.trim();
    if uri.is_empty() || uri.starts_with(INLINE_ATTACHMENT_URI_PREFIX) {
        return None;
    }
    if is_data_uri(uri) {
        return decode_data_pasted_text_uri(uri);
    }
    let path = crate::local_path_from_file_uri(uri).or_else(|| {
        let candidate = std::path::Path::new(uri);
        candidate.is_absolute().then(|| candidate.to_path_buf())
    })?;
    read_bounded_local_pasted_text(&path)
}

/// Expands collapsed pasted-text attachments back into prompt text at their
/// original inline offsets, returning `(expanded_text, remaining_attachments)`.
///
/// The timeline continues to store the compact prompt text and pasted-text
/// `MessageAttachment` records so UI surfaces render clean placeholder blocks,
/// while agent providers, steering turns, cloud assistants, and context bridges
/// receive the verbatim pasted text inline.
pub fn expand_pasted_text_attachments(
    text: &str,
    attachments: &[MessageAttachment],
) -> (String, Vec<MessageAttachment>) {
    if !attachments.iter().any(is_pasted_text_attachment) {
        return (text.to_string(), attachments.to_vec());
    }

    let mut positioned = Vec::new();
    let mut unpositioned = Vec::new();
    let mut remaining = Vec::with_capacity(attachments.len());

    for (index, attachment) in attachments.iter().enumerate() {
        if !is_pasted_text_attachment(attachment) {
            remaining.push(attachment.clone());
            continue;
        }
        let content = read_pasted_text_attachment_content(attachment)
            .unwrap_or_else(|| attachment.display_label().to_string());
        if let Some(offset) = attachment.inline_text_offset {
            positioned.push((offset as usize, index, content));
        } else {
            unpositioned.push(content);
        }
    }

    positioned.sort_by_key(|(offset, index, _)| (*offset, *index));
    let extra_bytes: usize = positioned
        .iter()
        .map(|(_, _, content)| content.len())
        .chain(unpositioned.iter().map(String::len))
        .fold(0usize, usize::saturating_add);
    let mut expanded = String::with_capacity(text.len().saturating_add(extra_bytes));
    let mut cursor = 0usize;

    for (offset, _, content) in positioned {
        let byte = utf16_offset_to_byte(text, offset).clamp(cursor, text.len());
        expanded.push_str(&text[cursor..byte]);
        cursor = byte;
        if !expanded.is_empty()
            && !expanded.ends_with(char::is_whitespace)
            && !content.starts_with(char::is_whitespace)
        {
            expanded.push(' ');
        }
        expanded.push_str(&content);
        if text[cursor..]
            .chars()
            .next()
            .is_some_and(|character| !character.is_whitespace())
            && !content.ends_with(char::is_whitespace)
        {
            expanded.push(' ');
        }
    }
    expanded.push_str(&text[cursor..]);

    for content in unpositioned {
        if !expanded.is_empty() {
            if expanded.ends_with('\n') {
                expanded.push('\n');
            } else {
                expanded.push_str("\n\n");
            }
        }
        expanded.push_str(&content);
    }

    (expanded, remaining)
}

/// Whether `uri` is a `data:` URI, checked in O(1) without allocating or
/// scanning the payload body.
pub fn is_data_uri(uri: &str) -> bool {
    has_ascii_prefix_ignore_case(uri.trim(), b"data:")
}

/// Whether `uri` is an inline `data:image/...` URI, checked in O(1) without
/// allocating or scanning multi-megabyte base64 payloads.
pub fn is_data_image_uri(uri: &str) -> bool {
    has_ascii_prefix_ignore_case(uri.trim(), b"data:image/")
}

pub fn inline_attachment_index(uri: &str) -> Option<usize> {
    uri.strip_prefix(INLINE_ATTACHMENT_URI_PREFIX)
        .and_then(|index| index.parse().ok())
}

/// Infers an image MIME type from a path or `file://` URI string's extension.
pub fn infer_image_mime_from_path(path: &str) -> Option<&'static str> {
    let trimmed = path.split(['?', '#']).next().unwrap_or(path).trim();
    let filename = trimmed.rsplit(['/', '\\']).next()?;
    let (_, ext) = filename.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "tif" | "tiff" => Some("image/tiff"),
        "svg" => Some("image/svg+xml"),
        "pbm" => Some("image/x-portable-bitmap"),
        "pgm" => Some("image/x-portable-graymap"),
        "ppm" => Some("image/x-portable-pixmap"),
        "pnm" => Some("image/x-portable-anymap"),
        _ => None,
    }
}

/// Structured JSON input keys that commonly carry a file or image path on
/// read tool calls (`read`, `view_file`, `view_image`, etc.).
pub const TOOL_IMAGE_PATH_KEYS: &[&str] = &[
    "file_path",
    "FilePath",
    "path",
    "filePath",
    "absolute_path",
    "AbsolutePath",
    "target_file",
    "TargetFile",
    "targetFile",
    "file",
    "image_path",
    "ImagePath",
    "imagePath",
];

fn looks_like_windows_drive_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Extracts a raw path string from a tool call's structured JSON input
/// (`raw_extension.raw_input` or `input_summary`).
pub fn tool_call_image_input_path(tool: &ToolCallPayload) -> Option<String> {
    let source = tool
        .raw_extension
        .as_ref()
        .and_then(|extension| extension.raw_input.as_deref())
        .filter(|source| !source.trim().is_empty())
        .or(tool.input_summary.as_deref())?
        .trim();
    let serde_json::Value::Object(object) =
        serde_json::from_str::<serde_json::Value>(source).ok()?
    else {
        return None;
    };
    TOOL_IMAGE_PATH_KEYS.iter().find_map(|key| {
        object
            .get(*key)?
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

/// Strips optional leading read-verb and `"image "` prefixes from a tool
/// summary or target line so a bare image path can be parsed cleanly.
pub fn strip_image_read_target_prefix(raw: &str) -> &str {
    let mut target = raw.trim();
    for prefix in [
        "reading ", "Reading ", "viewed ", "Viewed ", "read ", "Read ", "view ", "View ",
    ] {
        if let Some(rest) = target.strip_prefix(prefix) {
            target = rest.trim_start();
            break;
        }
    }
    target
        .strip_prefix("image ")
        .or_else(|| target.strip_prefix("Image "))
        .unwrap_or(target)
        .trim()
}

/// Returns the inferred image MIME type when `raw` names a local (absolute,
/// `file://`, or workspace-relative) image file rather than a remote URL,
/// `asset:` URI, or inline `data:` URI.
pub fn local_image_read_reference_mime(raw: &str) -> Option<&'static str> {
    let raw = raw.trim();
    if raw.is_empty() || is_data_uri(raw) {
        return None;
    }
    if has_ascii_prefix_ignore_case(raw, b"file:") {
        let decoded = crate::local_path_string_from_file_uri(raw)?;
        return infer_image_mime_from_path(&decoded);
    }
    if !looks_like_windows_drive_path(raw)
        && !std::path::Path::new(raw).is_absolute()
        && url::Url::parse(raw).is_ok()
    {
        return None;
    }
    infer_image_mime_from_path(raw)
}

/// Resolves a local image read reference (`file://`, absolute path, or
/// workspace-relative path) to a lexically normalized host [`std::path::PathBuf`]
/// and its inferred image MIME type without touching the filesystem.
pub fn resolve_local_image_read_path(
    raw: &str,
    workspace_root: Option<&str>,
) -> Option<(std::path::PathBuf, &'static str)> {
    let raw = raw.trim();
    if raw.is_empty() || is_data_uri(raw) {
        return None;
    }
    let path = if has_ascii_prefix_ignore_case(raw, b"file:") {
        std::path::PathBuf::from(crate::local_path_string_from_file_uri(raw)?)
    } else if looks_like_windows_drive_path(raw) || std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else if url::Url::parse(raw).is_ok() {
        return None;
    } else {
        std::path::PathBuf::from(raw)
    };
    let is_abs = path.is_absolute() || path.has_root() || looks_like_windows_drive_path(raw);
    let path = if is_abs {
        path
    } else {
        let root = workspace_root?.trim();
        if root.is_empty() {
            return None;
        }
        let root_path = crate::local_path_string_from_file_uri(root)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(root));
        root_path.join(path)
    };
    let normalized = normalize_lexical_path(path);
    let mime = infer_image_mime_from_path(&normalized.to_string_lossy())?;
    Some((normalized, mime))
}

fn normalize_lexical_path(path: std::path::PathBuf) -> std::path::PathBuf {
    let mut normalized = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

fn normalized_tool_terms(value: &str) -> String {
    let mut terms = String::with_capacity(value.len());
    let mut previous_was_lower_or_digit = false;
    let mut previous_was_separator = true;
    for character in value.trim().chars() {
        if character.is_ascii_alphanumeric() {
            if character.is_ascii_uppercase()
                && previous_was_lower_or_digit
                && !previous_was_separator
            {
                terms.push(' ');
            }
            terms.push(character.to_ascii_lowercase());
            previous_was_lower_or_digit =
                character.is_ascii_lowercase() || character.is_ascii_digit();
            previous_was_separator = false;
        } else if !previous_was_separator && !terms.is_empty() {
            terms.push(' ');
            previous_was_lower_or_digit = false;
            previous_was_separator = true;
        }
    }
    terms.truncate(terms.trim_end().len());
    terms
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolSemanticCategory {
    FileRead,
    Other,
}

fn classify_tool_semantic_category(value: &str) -> Option<ToolSemanticCategory> {
    let terms = normalized_tool_terms(value);
    let has_any = |candidates: &[&str]| {
        terms
            .split_whitespace()
            .any(|term| candidates.contains(&term))
    };

    if value.trim_start().starts_with("mcp__")
        || has_any(&["todo", "todos", "plan", "checklist"])
        || has_any(&[
            "command",
            "execute",
            "exec",
            "shell",
            "terminal",
            "bash",
            "powershell",
            "run",
            "ran",
        ])
        || has_any(&["web", "fetch", "url", "browse", "http", "https"])
        || has_any(&["search", "searched", "grep", "find", "query", "rg"])
        || has_any(&[
            "list",
            "listed",
            "glob",
            "directory",
            "directories",
            "folder",
            "folders",
            "tree",
        ])
        || has_any(&["delete", "deleted", "remove", "removed", "trash"])
        || has_any(&["create", "created", "write", "wrote", "add", "added", "new"])
        || has_any(&[
            "edit", "edited", "patch", "patched", "replace", "replaced", "update", "updated",
        ])
    {
        Some(ToolSemanticCategory::Other)
    } else if has_any(&[
        "read",
        "view",
        "viewed",
        "open",
        "opened",
        "inspect",
        "inspected",
        "load",
        "loaded",
    ]) {
        Some(ToolSemanticCategory::FileRead)
    } else if has_any(&[
        "agent",
        "subagent",
        "collaboration",
        "delegate",
        "task",
        "image",
        "picture",
        "photo",
        "mcp",
        "plugin",
        "integration",
        "skill",
    ]) {
        Some(ToolSemanticCategory::Other)
    } else {
        None
    }
}

/// Whether `tool` represents a non-failed file/image read tool call (`read`,
/// `read_file`, `view_file`, `view_image`, etc.), matching the activity
/// classifier used by desktop and mobile timelines.
pub fn is_file_read_tool_call(tool: &ToolCallPayload) -> bool {
    if tool.status == ToolCallStatus::Failed {
        return false;
    }
    classify_tool_semantic_category(&tool.tool_name)
        .or_else(|| classify_tool_semantic_category(&tool.summary))
        == Some(ToolSemanticCategory::FileRead)
}

/// Extracts the raw local image path/URI referenced by a successful file-read
/// [`ToolCallPayload`] (checking single location URI, structured JSON input
/// keys, and stripped summary target).
pub fn tool_call_image_read_reference(tool: &ToolCallPayload) -> Option<String> {
    if !is_file_read_tool_call(tool) {
        return None;
    }
    if let Some(uri) = tool
        .raw_extension
        .as_ref()
        .filter(|extension| extension.locations.len() == 1)
        .and_then(|extension| extension.locations.first())
        .map(|location| location.uri.as_str())
        && local_image_read_reference_mime(uri).is_some()
    {
        return Some(uri.trim().to_string());
    }
    if let Some(raw) = tool_call_image_input_path(tool)
        && local_image_read_reference_mime(&raw).is_some()
    {
        return Some(raw);
    }
    let target = strip_image_read_target_prefix(&tool.summary);
    if local_image_read_reference_mime(target).is_some() {
        return Some(target.to_string());
    }
    None
}

/// Extracts the raw local image path/URI referenced by a successful image-read
/// [`TimelinePayload`] (`FileOperation(Read)` or read `ToolCall`).
pub fn timeline_payload_image_read_reference(payload: &TimelinePayload) -> Option<String> {
    match payload {
        TimelinePayload::FileOperation(file)
            if file.operation == FileOperationKind::Read
                && local_image_read_reference_mime(&file.path).is_some() =>
        {
            Some(file.path.trim().to_string())
        }
        TimelinePayload::ToolCall(tool) => tool_call_image_read_reference(tool),
        _ => None,
    }
}

/// Returns the image MIME type when `attachment` references a host-local image
/// file (`file://...` or an absolute POSIX/Windows filesystem path) that a
/// remote client cannot read from its own disk.
pub fn host_local_image_attachment_mime(attachment: &MessageAttachment) -> Option<String> {
    let uri = attachment.uri.as_deref()?.trim();
    if uri.is_empty()
        || has_ascii_prefix_ignore_case(uri, b"data:")
        || has_ascii_prefix_ignore_case(uri, b"http://")
        || has_ascii_prefix_ignore_case(uri, b"https://")
        || uri.starts_with(crate::UI_SURFACE_QUOTE_URI_PREFIX)
        || uri.starts_with(INLINE_ATTACHMENT_URI_PREFIX)
    {
        return None;
    }
    let decoded_uri;
    let path_part = if let Some(decoded) = crate::local_path_string_from_file_uri(uri) {
        decoded_uri = decoded;
        decoded_uri.as_str()
    } else if uri.starts_with('/') || uri.starts_with("\\\\") {
        uri
    } else {
        let bytes = uri.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            uri
        } else {
            return None;
        }
    };
    if let Some(mime) = attachment
        .mime_type
        .as_deref()
        .map(str::trim)
        .filter(|value| has_ascii_prefix_ignore_case(value, b"image/"))
    {
        return Some(mime.to_ascii_lowercase());
    }
    infer_image_mime_from_path(path_part).map(str::to_string)
}

impl TimelinePayload {
    /// Whether this payload holds fields that [`Self::into_summary`] removes.
    pub fn carries_tool_detail(&self) -> bool {
        match self {
            Self::ToolCall(tool) => tool
                .raw_extension
                .as_ref()
                .is_some_and(AgentEventRawExtension::carries_tool_detail),
            Self::Command(command) => command
                .raw_extension
                .as_ref()
                .is_some_and(AgentEventRawExtension::carries_tool_detail),
            Self::FileOperation(file) => {
                file.old_text.is_some()
                    || file.new_text.is_some()
                    || file.patch.is_some()
                    || file
                        .raw_extension
                        .as_ref()
                        .is_some_and(AgentEventRawExtension::carries_tool_detail)
            }
            Self::WebSearch(search) => search
                .raw_extension
                .as_ref()
                .is_some_and(AgentEventRawExtension::carries_tool_detail),
            Self::ImageGeneration(image) => image
                .raw_extension
                .as_ref()
                .is_some_and(AgentEventRawExtension::carries_tool_detail),
            // Their collapsed rows read the bounded output and metadata, so
            // only a full detail is withheld from them.
            Self::Collaboration(collaboration) => collaboration
                .raw_extension
                .as_ref()
                .is_some_and(AgentEventRawExtension::carries_full_detail),
            Self::TodoUpdate(todo) => todo
                .raw_extension
                .as_ref()
                .is_some_and(AgentEventRawExtension::carries_full_detail),
            _ => false,
        }
    }

    /// The tool extension of an activity payload.
    pub fn raw_extension(&self) -> Option<&AgentEventRawExtension> {
        match self {
            Self::ToolCall(tool) => tool.raw_extension.as_ref(),
            Self::Command(command) => command.raw_extension.as_ref(),
            Self::FileOperation(file) => file.raw_extension.as_ref(),
            Self::WebSearch(search) => search.raw_extension.as_ref(),
            Self::ImageGeneration(image) => image.raw_extension.as_ref(),
            Self::Collaboration(collaboration) => collaboration.raw_extension.as_ref(),
            Self::TodoUpdate(todo) => todo.raw_extension.as_ref(),
            _ => None,
        }
    }

    /// The tool extension of an activity payload, to change.
    pub fn raw_extension_mut(&mut self) -> Option<&mut AgentEventRawExtension> {
        match self {
            Self::ToolCall(tool) => tool.raw_extension.as_mut(),
            Self::Command(command) => command.raw_extension.as_mut(),
            Self::FileOperation(file) => file.raw_extension.as_mut(),
            Self::WebSearch(search) => search.raw_extension.as_mut(),
            Self::ImageGeneration(image) => image.raw_extension.as_mut(),
            Self::Collaboration(collaboration) => collaboration.raw_extension.as_mut(),
            Self::TodoUpdate(todo) => todo.raw_extension.as_mut(),
            _ => None,
        }
    }

    /// Moves the full tool detail out for storage beside the row.
    ///
    /// The payload keeps a marker that the detail exists, so it is stored and
    /// sent at the row's own small size.
    pub fn take_full_detail(&mut self) -> Option<AgentEventFullDetail> {
        self.raw_extension_mut()?.take_full_detail()
    }

    /// Storage keeps a full detail for this payload's row that the payload
    /// does not hold.
    pub fn withholds_full_detail(&self) -> bool {
        self.raw_extension()
            .is_some_and(AgentEventRawExtension::withholds_full_detail)
    }

    /// Removes the unbounded tool detail from this payload.
    ///
    /// What survives is exactly what a collapsed activity row renders: the
    /// action, its target, the bounded invocation source, and the file path.
    /// Everything a reader only sees after opening the activity — captured
    /// output, content blocks, metadata, and file snapshots — is dropped.
    pub fn into_summary(self) -> Self {
        match self {
            Self::ToolCall(mut tool) => {
                tool.raw_extension = tool.raw_extension.map(AgentEventRawExtension::into_summary);
                Self::ToolCall(tool)
            }
            Self::Command(mut command) => {
                command.raw_extension = command
                    .raw_extension
                    .map(AgentEventRawExtension::into_summary);
                Self::Command(command)
            }
            Self::WebSearch(mut search) => {
                search.raw_extension = search
                    .raw_extension
                    .map(AgentEventRawExtension::into_summary);
                Self::WebSearch(search)
            }
            Self::ImageGeneration(mut image) => {
                image.raw_extension = image
                    .raw_extension
                    .map(AgentEventRawExtension::into_summary);
                Self::ImageGeneration(image)
            }
            Self::FileOperation(mut file) => {
                file.old_text = None;
                file.new_text = None;
                file.patch = None;
                file.raw_extension = file.raw_extension.map(AgentEventRawExtension::into_summary);
                Self::FileOperation(file)
            }
            Self::Collaboration(mut collaboration) => {
                collaboration.raw_extension = collaboration
                    .raw_extension
                    .map(AgentEventRawExtension::without_full_detail);
                Self::Collaboration(collaboration)
            }
            Self::TodoUpdate(mut todo) => {
                todo.raw_extension = todo
                    .raw_extension
                    .map(AgentEventRawExtension::without_full_detail);
                Self::TodoUpdate(todo)
            }
            other => other,
        }
    }

    /// A cheap estimate of the memory and wire cost this payload carries.
    ///
    /// String bytes dominate every payload, so summing them (plus a small
    /// per-value overhead for the surrounding JSON) tracks both the resident
    /// cost a cache holds and the size a page spends against its byte budget.
    /// It is deliberately allocation-free: readers call it per item per page.
    pub fn approximate_bytes(&self) -> usize {
        /// The JSON scaffolding around one payload value.
        const ENVELOPE_BYTES: usize = 64;
        /// The JSON scaffolding around one array element or map entry.
        const ELEMENT_BYTES: usize = 24;
        fn text(value: &str) -> usize {
            value.len()
        }
        fn optional(value: &Option<String>) -> usize {
            value.as_deref().map_or(0, text)
        }
        fn raw(extension: &Option<AgentEventRawExtension>) -> usize {
            extension.as_ref().map_or(0, |extension| {
                extension.display_output.as_deref().map_or(0, text)
                    + extension
                        .full_detail
                        .as_ref()
                        .map_or(0, |detail| detail.text_bytes())
                    + extension.raw_input.as_deref().map_or(0, text)
                    + extension
                        .raw_output
                        .as_ref()
                        .map_or(0, |output| text(&output.text))
                    + extension
                        .content_blocks
                        .iter()
                        .map(|block| {
                            text(&block.block_type)
                                + text(&block.summary)
                                + optional(&block.mime_type)
                                + optional(&block.data)
                                + optional(&block.uri)
                                + ELEMENT_BYTES
                        })
                        .sum::<usize>()
                    + extension
                        .locations
                        .iter()
                        .map(|location| text(&location.uri) + ELEMENT_BYTES)
                        .sum::<usize>()
                    + extension
                        .meta
                        .iter()
                        .map(|(key, value)| text(key) + text(value) + ELEMENT_BYTES)
                        .sum::<usize>()
            })
        }
        let body = match self {
            Self::UserMessage(message) => {
                text(&message.text)
                    + message
                        .attachments
                        .iter()
                        .map(|attachment| {
                            text(&attachment.label)
                                + optional(&attachment.mime_type)
                                + optional(&attachment.uri)
                                + ELEMENT_BYTES
                        })
                        .sum::<usize>()
            }
            Self::AgentMessageDelta(delta) => text(&delta.text_delta),
            Self::AgentMessage(message) => text(&message.text),
            Self::Reasoning(reasoning) => text(&reasoning.text),
            Self::Plan(plan) => {
                text(&plan.title)
                    + plan
                        .steps
                        .iter()
                        .map(|step| text(&step.title) + ELEMENT_BYTES)
                        .sum::<usize>()
            }
            Self::Goal(goal) => text(&goal.message.clone().unwrap_or_default()),
            Self::ToolCall(tool) => {
                text(&tool.tool_call_id)
                    + text(&tool.tool_name)
                    + text(&tool.summary)
                    + optional(&tool.input_summary)
                    + optional(&tool.output_summary)
                    + raw(&tool.raw_extension)
            }
            Self::Command(command) => {
                text(&command.command)
                    + optional(&command.cwd)
                    + optional(&command.output_summary)
                    + raw(&command.raw_extension)
            }
            Self::FileOperation(file) => {
                text(&file.path)
                    + text(&file.summary)
                    + optional(&file.old_text)
                    + optional(&file.new_text)
                    + file.patch.as_ref().map_or(0, |patch| text(&patch.text))
                    + raw(&file.raw_extension)
            }
            Self::WebSearch(search) => {
                text(&search.query) + optional(&search.result_summary) + raw(&search.raw_extension)
            }
            Self::TodoUpdate(todo) => {
                text(&todo.title)
                    + todo
                        .items
                        .iter()
                        .map(|item| text(&item.title) + ELEMENT_BYTES)
                        .sum::<usize>()
                    + raw(&todo.raw_extension)
            }
            Self::Collaboration(collaboration) => {
                text(&collaboration.action)
                    + text(&collaboration.summary)
                    + optional(&collaboration.agent_label)
                    + raw(&collaboration.raw_extension)
            }
            Self::ImageGeneration(image) => {
                text(&image.summary)
                    + optional(&image.mime_type)
                    + optional(&image.image_reference)
                    + raw(&image.raw_extension)
            }
            Self::GitNotice(notice) => text(&notice.summary),
            Self::SystemNotice(notice) => text(&notice.message),
            Self::Error(error) => text(&error.code) + text(&error.message),
            Self::Retry(retry) => optional(&retry.reason),
            // A permission card keeps its command, plan or diff whole (up to
            // 32K characters per field), so it is counted like a tool row.
            Self::PermissionRequest(request) => {
                256 + text(&request.title)
                    + request
                        .details
                        .iter()
                        .map(|detail| text(&detail.label) + text(&detail.value) + ELEMENT_BYTES)
                        .sum::<usize>()
                    + request
                        .response_options
                        .iter()
                        .map(|option| text(&option.option_id) + text(&option.label) + ELEMENT_BYTES)
                        .sum::<usize>()
            }
            // Elicitations carry bounded titles and options; they are never a
            // page's cost driver.
            Self::ElicitationRequest(_) => 256,
            Self::PermissionResolution(_) | Self::ElicitationResolution(_) => 0,
            Self::UiSurface(surface) => {
                text(&surface.title)
                    + optional(&surface.subtitle)
                    + text(&surface.fallback_markdown)
                    + surface
                        .spec
                        .as_ref()
                        .map_or(0, |spec| spec.node_count() * 128)
            }
            Self::UiSurfaceAction(action) => {
                optional(&action.action_id) + text(&action.summary) + 64
            }
        };
        body.saturating_add(ENVELOPE_BYTES)
    }

    /// The inline attachment bytes a paired client never receives.
    ///
    /// These are not "tool detail": the local summary keeps them on purpose.
    /// The page budget still has to discount them, or one pasted photograph
    /// would consume the whole window that a phone then receives without it.
    pub fn stripped_inline_attachment_bytes(&self) -> usize {
        match self {
            Self::UserMessage(message) => message
                .attachments
                .iter()
                .filter(|attachment| {
                    attachment
                        .uri
                        .as_deref()
                        .is_some_and(|uri| uri.starts_with("data:"))
                })
                .filter_map(|attachment| attachment.uri.as_deref())
                .map(str::len)
                .sum(),
            _ => 0,
        }
    }

    /// The bytes [`Self::into_summary`] would remove from this payload.
    pub fn stripped_tool_detail_bytes(&self) -> usize {
        let complete = self.approximate_bytes();
        if !self.carries_tool_detail() {
            return 0;
        }
        complete.saturating_sub(self.clone().into_summary().approximate_bytes())
    }
}

fn latest_timeline_turn_slice(items: &[TimelineItem]) -> Option<&[TimelineItem]> {
    let latest_boundary = items.iter().rposition(|item| {
        item.kind == TimelineItemKind::UserMessage
            || is_agent_initiated_turn_notice(item)
            || (item.kind == TimelineItemKind::Error && item.provider_correlation_id.is_none())
    });
    let turn_items = &items[latest_boundary.unwrap_or_default()..];
    let has_turn_content = latest_boundary.is_some()
        || turn_items.iter().any(|item| {
            matches!(
                item.source,
                TimelineSource::Agent | TimelineSource::Provider
            ) && item.kind != TimelineItemKind::SystemNotice
        });
    has_turn_content.then_some(turn_items)
}

fn is_explicit_turn_cancellation_item(item: &TimelineItem) -> bool {
    match &item.payload {
        TimelinePayload::SystemNotice(notice) => notice
            .message
            .trim()
            .strip_prefix("ACP turn stopped:")
            .map(str::trim)
            .is_some_and(|reason| {
                matches!(
                    reason.to_ascii_lowercase().as_str(),
                    "cancelled" | "canceled" | "interrupted"
                )
            }),
        TimelinePayload::Error(error) => matches!(
            error.code.trim().to_ascii_lowercase().as_str(),
            "agent_turn_interrupted"
                | "acp_turn_cancelled"
                | "acp_turn_canceled"
                | "turn_cancelled"
                | "turn_interrupted"
        ),
        _ => false,
    }
}

/// Returns whether the latest conversational turn has an explicit final Agent
/// message. `None` means the timeline has no conversational turn to continue.
pub fn latest_timeline_turn_ended_normally(items: &[TimelineItem]) -> Option<bool> {
    let turn_items = latest_timeline_turn_slice(items)?;

    // An exhausted automatic retry is a terminal failure for the current
    // conversational turn, even if a late provider snapshot also carries a
    // synthetic final message. Otherwise the UI could hide continuation after
    // the retry budget was already spent.
    if turn_items.iter().any(|item| {
        matches!(
            &item.payload,
            TimelinePayload::Retry(AgentRetryPayload {
                phase: RetryPhase::Exhausted,
                ..
            })
        )
    }) {
        return Some(false);
    }

    let latest_conversational_item = turn_items.iter().rev().find(|item| {
        matches!(
            item.source,
            TimelineSource::Agent | TimelineSource::Provider
        ) && item.kind != TimelineItemKind::SystemNotice
    });
    Some(latest_conversational_item.is_some_and(|item| {
        matches!(
            &item.payload,
            TimelinePayload::AgentMessage(message) if message.is_final
        )
    }))
}

/// Returns whether the latest unfinished conversational turn was explicitly
/// cancelled or interrupted rather than failing abnormally.
///
/// Manual continuation still consults [`latest_timeline_turn_ended_normally`]
/// so users can explicitly resume a cancelled turn, while automatic
/// continuation suppresses retries when this returns `true`.
pub fn latest_timeline_turn_was_explicitly_cancelled(items: &[TimelineItem]) -> bool {
    if latest_timeline_turn_ended_normally(items) == Some(true) {
        return false;
    }
    let Some(turn_items) = latest_timeline_turn_slice(items) else {
        return false;
    };
    let Some(cancelled_index) = turn_items
        .iter()
        .rposition(is_explicit_turn_cancellation_item)
    else {
        return false;
    };
    !turn_items[cancelled_index + 1..].iter().any(|item| {
        (item.kind != TimelineItemKind::SystemNotice
            && matches!(
                item.source,
                TimelineSource::Agent | TimelineSource::Provider | TimelineSource::User
            ))
            || matches!(
                item.payload,
                TimelinePayload::Error(_) | TimelinePayload::Retry(_)
            )
    })
}

/// Returns whether an error code represents a structural turn-fence or
/// durable-binding conflict that cannot recover by replaying `continue_turn`.
pub fn is_auto_continue_terminal_error_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "turn_execution_identity_mismatch"
            | "turn_execution_identity_missing"
            | "turn_execution_runtime_requirement_missing"
            | "message_submission_runtime_binding_mismatch"
            | "message_submission_runtime_binding_missing"
            | "message_submission_runtime_gate_changed"
    )
}

/// Returns the error code of the latest unfinished conversational turn when it
/// terminated in a provider/agent error item.
pub fn latest_timeline_turn_error_code(items: &[TimelineItem]) -> Option<&str> {
    if latest_timeline_turn_ended_normally(items) == Some(true) {
        return None;
    }
    let turn_items = latest_timeline_turn_slice(items)?;
    let latest_item = turn_items.iter().rev().find(|item| {
        matches!(
            item.source,
            TimelineSource::Agent | TimelineSource::Provider
        ) && item.kind != TimelineItemKind::SystemNotice
    })?;
    match &latest_item.payload {
        TimelinePayload::Error(error) => Some(error.code.as_str()),
        _ => None,
    }
}

/// Returns whether the latest unfinished conversational turn ended in a
/// non-recoverable or fence-mismatch error that automatic continuation must
/// not retry.
///
/// Manual continuation remains available so the user can retry explicitly
/// after addressing the underlying runtime issue.
pub fn latest_timeline_turn_blocks_auto_continue(items: &[TimelineItem]) -> bool {
    if latest_timeline_turn_ended_normally(items) == Some(true) {
        return false;
    }
    let Some(turn_items) = latest_timeline_turn_slice(items) else {
        return false;
    };
    let Some(latest_item) = turn_items.iter().rev().find(|item| {
        matches!(
            item.source,
            TimelineSource::Agent | TimelineSource::Provider
        ) && item.kind != TimelineItemKind::SystemNotice
    }) else {
        return false;
    };
    match &latest_item.payload {
        TimelinePayload::Error(error) => {
            !error.recoverable || is_auto_continue_terminal_error_code(&error.code)
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePage {
    pub session_id: VibexSessionId,
    pub items: Vec<TimelineItem>,
    pub start_sequence: Option<i64>,
    pub end_sequence: Option<i64>,
    pub has_older: bool,
    pub has_newer: bool,
    /// Whether the page's oldest item begins a conversational turn.
    ///
    /// A reader prepends a page above what it already holds, so a page that
    /// opens inside a turn hands that turn over in pieces: the rows added below
    /// it are older than the ones on screen, and the turn's own header — when it
    /// started, how long it worked — moves under the reader. A read looks for a
    /// turn boundary for this end, and this says whether it found one: the one
    /// turn a page opens in is the one a client has to be careful about.
    #[serde(default = "timeline_page_starts_at_turn_start_default")]
    pub starts_at_turn_start: bool,
    /// Where the turn this page opens inside begins, when it opens inside one.
    ///
    /// [`Self::starts_at_turn_start`] only says the oldest row is not a turn
    /// boundary. This says which turn it is inside and when that turn began,
    /// which is the anchor its header counts from: the page's own oldest row is
    /// somewhere in the middle of that turn, so a reader that only had the rows
    /// would date the turn from a row that is not its start — and move the
    /// number once the older rows arrive.
    ///
    /// The pair travels with the page because only the read that produced the
    /// page knows it, and it is one indexed probe where the page was cut
    /// anyway. It is `None` for a page that opens on a turn boundary, and for a
    /// peer too old to report one.
    #[serde(default)]
    pub leading_turn_start: Option<TimelineTurnStart>,
    /// Rows this page deliberately skipped even though the store still holds
    /// them.
    ///
    /// A client has two ways to learn that a window is not the whole history:
    /// `has_older` says something sits below the oldest row, and `has_newer`
    /// says something sits above the newest one. Neither can describe a window
    /// missing rows *in the middle* of its own span, and that is what a page
    /// assembled from two bands is: the newest rows of a live turn plus the
    /// turns above it, with the live turn's middle left out because the stream
    /// writing it was going to deliver that part.
    ///
    /// Only the read knows which of those rows exist, so only the read can say
    /// so. A client that installs such a page as a complete projection shows a
    /// conversation with a hole in it and — because `has_older` is false at the
    /// session's first row — never fetches the missing part back.
    ///
    /// `None` means the page omitted nothing the store holds, and is also what
    /// a peer too old to report a gap sends. A client must read it as "nothing
    /// known to be missing": proof of contiguity is the gap being absent, not
    /// the field being absent.
    #[serde(default)]
    pub omitted: Option<TimelineSequenceGap>,
}

/// A range of stored rows a page did not carry.
///
/// The bounds are the sequences of the rows on either side of the omission, so
/// the range itself is exclusive: the missing rows are those with
/// `after < sequence < before`. Both ends are rows the reader already has,
/// which is what makes the gap addressable — a read addressed `before` the
/// upper bound lands on exactly the rows this page skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSequenceGap {
    /// The newest row below the omission, carried by the page.
    pub after: i64,
    /// The oldest row above the omission, carried by the page.
    pub before: i64,
}

impl TimelineSequenceGap {
    /// Whether this describes a range that actually skips stored rows.
    ///
    /// Adjacent sequences leave nothing out, so a page that reports such a
    /// pair is making no claim at all and should not be treated as partial.
    pub fn is_empty(&self) -> bool {
        self.before <= self.after.saturating_add(1)
    }
}

/// The first row of the turn a page opens inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTurnStart {
    /// The sequence the turn begins at.
    pub sequence: i64,
    /// When the turn began, read from that row exactly as the turn projection
    /// reads it, so a header built from this and a header built from the row
    /// itself agree.
    pub timestamp_ms: i64,
}

/// Assume a boundary when a peer does not report one.
///
/// An older peer cuts pages wherever its budget ended; treating its pages as cut
/// would hold a reader in a loading state their history could never leave, so a
/// missing answer reads as the behavior that peer had.
fn timeline_page_starts_at_turn_start_default() -> bool {
    true
}

/// How much of a prompt a turn index entry keeps.
///
/// An entry exists to label a navigation slot, not to re-serve the message: the
/// body is read back from the timeline item when a reader opens the turn. One
/// hundred and sixty characters cover what a card shows without making a
/// thousand-turn index cost a megabyte.
pub const TIMELINE_TURN_INDEX_TITLE_MAX_CHARS: usize = 160;

/// One user turn as a navigation index entry.
///
/// The timeline is read as windows, so a client that only holds the newest
/// window cannot number or even name the turns above it. This is the cheap
/// answer to that: every user message the session holds, in order, with just
/// enough to address and label it. A turn's identity in the conversation
/// projection is `turn:<user item id>`, and [`Self::turn_id`] repeats it so a
/// reader can match an entry against the rows it may already hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTurnIndexEntry {
    /// The turn id the conversation projection gives the turn.
    pub turn_id: String,
    /// The sequence of the turn's user row. This is the addressing key: a
    /// window read can be asked for from here, and a loaded turn is matched
    /// back to its entry by it.
    pub sequence: i64,
    /// When the user row was recorded.
    pub timestamp_ms: i64,
    /// The first line of the prompt, bounded to
    /// [`TIMELINE_TURN_INDEX_TITLE_MAX_CHARS`]. Empty for a row whose payload
    /// carried no readable text.
    pub title: String,
}

impl TimelineTurnIndexEntry {
    /// The entry one stored user message projects to.
    pub fn from_user_message(
        item_id: TimelineItemId,
        sequence: i64,
        timestamp_ms: i64,
        payload: &UserMessagePayload,
    ) -> Self {
        Self {
            turn_id: format!("turn:{item_id}"),
            sequence,
            timestamp_ms,
            title: timeline_turn_index_title(&user_message_display_text(
                &payload.text,
                &payload.attachments,
            )),
        }
    }
}

/// The label a turn index entry carries for a prompt.
///
/// A prompt is often a pasted document or a stack trace, so the first line is
/// what names the turn. Whitespace is folded because the label is rendered on
/// one line, and the tail is cut rather than kept: the card clamps anyway, and
/// the index exists to stay small.
fn timeline_turn_index_title(text: &str) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or_default().trim();
    let mut title = String::with_capacity(line.len().min(TIMELINE_TURN_INDEX_TITLE_MAX_CHARS));
    let mut pending_space = false;
    let mut truncated = false;
    let mut written = 0_usize;
    for character in line.chars() {
        if character.is_whitespace() {
            pending_space = !title.is_empty();
            continue;
        }
        if written >= TIMELINE_TURN_INDEX_TITLE_MAX_CHARS {
            truncated = true;
            break;
        }
        written += 1;
        if pending_space {
            title.push(' ');
            pending_space = false;
        }
        title.push(character);
    }
    if truncated {
        title.pop();
        title.push('…');
    }
    title
}

/// One page of a session's turn index.
///
/// Pages are read from the newest end, so a client that only needs orientation
/// pays for a page and not for the archive. Entries inside a page stay in
/// conversation order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTurnIndex {
    pub session_id: VibexSessionId,
    /// Oldest first.
    pub entries: Vec<TimelineTurnIndexEntry>,
    /// Whether the session holds user turns below this page's oldest entry.
    pub has_older: bool,
    /// How many user turns the session holds in total.
    ///
    /// A page can be numbered against the whole conversation instead of
    /// against itself, which is what keeps a rail's numbers stable while the
    /// older pages are still travelling.
    pub total_turns: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineLiveEvent {
    pub session_id: VibexSessionId,
    pub sequence: i64,
    pub item: TimelineItem,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attachment(label: &str, offset: Option<u32>) -> MessageAttachment {
        MessageAttachment {
            label: label.to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///tmp/shot.png".to_string()),
            inline_text_offset: offset,
        }
    }

    /// A permission card carries its command and diff whole, so the page and
    /// replay budgets have to count them rather than a flat guess.
    #[test]
    fn a_permission_card_counts_its_text_against_the_budget() {
        use crate::permission::{
            PermissionActionDetail, PermissionRequestStatus, PermissionResponseKind,
            PermissionResponseOption, PermissionRiskCategory,
        };
        let card = |title: String, diff: String| {
            TimelinePayload::PermissionRequest(PermissionRequest {
                id: crate::ids::RequestId::new(),
                session_id: VibexSessionId::new(),
                project_id: None,
                workspace_id: None,
                provider_request_id: None,
                risk_category: PermissionRiskCategory::FileWrite,
                title,
                details: vec![PermissionActionDetail {
                    label: "diff".to_string(),
                    value: diff,
                }],
                allowed_responses: vec![PermissionResponseKind::Approve],
                response_options: vec![PermissionResponseOption {
                    option_id: "allow-once".to_string(),
                    label: "Yes".to_string(),
                    response: PermissionResponseKind::Approve,
                }],
                status: PermissionRequestStatus::Pending,
                requested_at_ms: 1,
                expires_at_ms: None,
            })
        };
        let small = card("Edit".to_string(), "+a".to_string()).approximate_bytes();
        assert!(small < 512, "{small}");
        let large = card("x".repeat(32 * 1024), "é".repeat(32 * 1024)).approximate_bytes();
        assert!(large >= 32 * 1024 + 2 * 32 * 1024, "{large}");
    }

    #[test]
    fn a_message_of_only_pictures_projects_to_their_labels() {
        // The case the sidebar showed a blank row for: a pasted image and no
        // prose. The label is what the writer saw in the composer.
        let text = user_message_display_text(
            "",
            &[
                attachment("粘贴的图片.png", None),
                attachment("shot.png", None),
            ],
        );
        assert_eq!(text, "粘贴的图片.png shot.png");
    }

    #[test]
    fn a_picture_sits_where_it_was_written() {
        let text = user_message_display_text("before  after", &[attachment("shot.png", Some(7))]);
        assert_eq!(text, "before shot.png after");
    }

    #[test]
    fn an_offset_is_counted_in_utf16_units() {
        let text = user_message_display_text("你好 世界", &[attachment("shot.png", Some(3))]);
        assert_eq!(text, "你好 shot.png 世界");
    }

    #[test]
    fn an_attachment_without_a_label_is_named_by_what_it_is() {
        let unnamed = MessageAttachment {
            label: String::new(),
            mime_type: Some("image/png".to_string()),
            uri: None,
            inline_text_offset: None,
        };
        assert_eq!(user_message_display_text("look", &[unnamed]), "look Image");

        let file = MessageAttachment {
            label: "  ".to_string(),
            mime_type: Some("text/plain".to_string()),
            uri: Some("file:///tmp/notes.txt".to_string()),
            inline_text_offset: None,
        };
        assert_eq!(
            user_message_display_text("read", &[file]),
            "read Attachment"
        );
    }

    #[test]
    fn a_message_with_no_attachments_is_its_own_text() {
        assert_eq!(user_message_display_text("plain text", &[]), "plain text");
    }

    fn completion_item(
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
            payload_depth: crate::TimelinePayloadDepth::Detail,
            payload,
        }
    }

    /// A row whose full detail is stored aside is a summary as it leaves
    /// storage, and a summary of it still drops its row output.
    #[test]
    fn a_row_with_its_full_detail_aside_reads_as_a_summary() {
        let mut extension = AgentEventRawExtension::new(
            Vec::new(),
            Some("{}".into()),
            Some(AgentEventRawOutput::new(AgentEventRawOutputMode::Snapshot, "out").0),
            Vec::new(),
            BTreeMap::new(),
            false,
        )
        .with_full_detail(Some(AgentEventFullDetail::new(
            None,
            Some("o".repeat(RAW_EVENT_TEXT_LIMIT * 2)),
            None,
            Vec::new(),
            false,
        )));
        let payload = |extension: AgentEventRawExtension| {
            TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "t".into(),
                tool_name: "execute".into(),
                status: ToolCallStatus::Completed,
                summary: "build".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: Some(extension),
            })
        };
        let session_id = VibexSessionId::new();

        // Holding its detail, the item is complete.
        let mut loaded = completion_item(
            &session_id,
            1,
            TimelineSource::Provider,
            payload(extension.clone()),
        );
        loaded.mark_withheld_full_detail();
        assert!(loaded.has_complete_payload());

        extension.take_full_detail();
        let mut stored =
            completion_item(&session_id, 1, TimelineSource::Provider, payload(extension));
        stored.mark_withheld_full_detail();
        assert!(!stored.has_complete_payload());
        let summary = stored.into_summary();
        assert!(!summary.has_complete_payload());
        let extension = summary.payload.raw_extension().unwrap();
        assert!(
            extension.raw_output.is_none(),
            "a summary drops the row output"
        );
        assert!(extension.has_full_detail, "and keeps the marker");
    }

    #[test]
    fn a_summary_item_keeps_the_conversation_and_drops_the_tool_detail() {
        let session_id = VibexSessionId::new();
        let mut item = TimelineItem {
            id: TimelineItemId::new(),
            session_id,
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Provider,
            kind: TimelineItemKind::FileOperation,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::FileOperation(FileOperationPayload {
                operation: FileOperationKind::Write,
                path: "src/lib.rs".into(),
                summary: "Created src/lib.rs".into(),
                old_text: None,
                new_text: Some("x".repeat(64 * 1024)),
                patch: None,
                raw_extension: Some(AgentEventRawExtension::new(
                    vec![AgentEventContentBlock::new("text", "block").0],
                    Some("{\"path\":\"src/lib.rs\"}".into()),
                    None,
                    Vec::new(),
                    BTreeMap::new(),
                    false,
                )),
            }),
        };
        let complete_bytes = item.payload.approximate_bytes();

        item = item.into_summary();
        assert_eq!(item.payload_depth, TimelinePayloadDepth::Summary);
        assert!(!item.has_complete_payload());
        assert!(item.payload.approximate_bytes() < complete_bytes / 8);
        let TimelinePayload::FileOperation(file) = &item.payload else {
            panic!("the payload kind survives a summary");
        };
        assert_eq!(file.path, "src/lib.rs");
        assert_eq!(file.old_text, None);
        assert_eq!(file.new_text, None);
        let extension = file
            .raw_extension
            .as_ref()
            .expect("the invocation survives a summary");
        assert!(extension.content_blocks.is_empty());
        assert!(extension.raw_input.is_some());
    }

    #[test]
    fn a_summary_command_preserves_description_meta_while_dropping_output_detail() {
        let session_id = VibexSessionId::new();
        let mut meta = BTreeMap::new();
        meta.insert(
            "description".into(),
            "Run desktop UI guard, fmt, and onboarding tests".into(),
        );
        meta.insert("tool_summary".into(), "Desktop UI guard".into());
        meta.insert("exit_code".into(), "1".into());
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id,
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Provider,
            kind: TimelineItemKind::Command,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::Command(CommandPayload {
                command: "pnpm check:desktop-ui && cargo fmt --check".into(),
                cwd: Some("/workspace".into()),
                status: CommandStatus::Started,
                exit_code: None,
                output_summary: None,
                raw_extension: Some(AgentEventRawExtension::new(
                    Vec::new(),
                    Some(r#"{"command_line":"pnpm check:desktop-ui && cargo fmt --check"}"#.into()),
                    Some(
                        AgentEventRawOutput::new(AgentEventRawOutputMode::Snapshot, "long output")
                            .0,
                    ),
                    Vec::new(),
                    meta,
                    false,
                )),
            }),
        };

        let remote = item.into_remote_summary();
        assert_eq!(remote.payload_depth, TimelinePayloadDepth::Summary);
        let TimelinePayload::Command(cmd) = &remote.payload else {
            panic!("command payload must survive summary");
        };
        let ext = cmd
            .raw_extension
            .as_ref()
            .expect("command extension survives summary");
        assert!(ext.raw_output.is_none());
        assert_eq!(
            ext.meta.get("description").map(String::as_str),
            Some("Run desktop UI guard, fmt, and onboarding tests")
        );
        assert_eq!(
            ext.meta.get("tool_summary").map(String::as_str),
            Some("Desktop UI guard")
        );
        assert!(
            !ext.meta.contains_key("exit_code"),
            "non-summary detail meta keys must still be stripped"
        );
    }

    #[test]
    fn a_summary_names_an_inline_attachment_without_its_payload() {
        let session = VibexSessionId::new();
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: session,
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::User,
            kind: TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text: "look".into(),
                attachments: vec![MessageAttachment {
                    label: "shot.png".into(),
                    mime_type: Some("image/png".into()),
                    uri: Some(format!("data:image/png;base64,{}", "A".repeat(4096))),
                    inline_text_offset: None,
                }],
                ..Default::default()
            }),
        };
        let complete_bytes = item.payload.approximate_bytes();

        // The desktop reads the local summary straight from the item and can
        // still open the picture, so the ordinary summary keeps the bytes.
        let local = item.clone().into_summary();
        assert!(local.has_complete_payload());
        let TimelinePayload::UserMessage(local_message) = &local.payload else {
            panic!("the payload kind survives a summary");
        };
        assert!(
            local_message.attachments[0]
                .uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("data:"))
        );

        // A paired phone gets the marker instead; the detail read still has
        // the payload.
        let remote = item.into_remote_summary();
        assert_eq!(remote.payload_depth, TimelinePayloadDepth::Summary);
        let TimelinePayload::UserMessage(message) = &remote.payload else {
            panic!("the payload kind survives a summary");
        };
        assert_eq!(
            message.attachments[0].uri.as_deref(),
            Some("vibex-inline-attachment://0")
        );
        assert_eq!(
            inline_attachment_index("vibex-inline-attachment://0"),
            Some(0)
        );
        assert!(
            remote.payload.approximate_bytes() < complete_bytes / 2,
            "the remote summary must not carry the inline payload"
        );
    }

    #[test]
    fn remote_summary_replaces_host_local_image_paths_but_preserves_non_image_files() {
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: 2,
            timestamp_ms: 2,
            source: TimelineSource::User,
            kind: TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text: "compare these".into(),
                attachments: vec![
                    MessageAttachment {
                        label: "粘贴的图片.png".into(),
                        mime_type: None,
                        uri: Some(
                            "file:///home/remote/.local/share/vibex/clipboard-attachments/clipboard-image-abc.png"
                                .into(),
                        ),
                        inline_text_offset: Some(0),
                    },
                    MessageAttachment {
                        label: "shot.webp".into(),
                        mime_type: Some("image/webp".into()),
                        uri: Some("/home/remote/shot.webp".into()),
                        inline_text_offset: Some(1),
                    },
                    MessageAttachment {
                        label: "main.rs".into(),
                        mime_type: Some("text/plain".into()),
                        uri: Some("file:///home/remote/repo/src/main.rs".into()),
                        inline_text_offset: None,
                    },
                ],
                mentions: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance: crate::MessageProvenance::HumanInput,
            }),
        };

        // Ordinary local summary leaves local paths untouched and keeps Detail depth.
        let local = item.clone().into_summary();
        assert_eq!(local.payload_depth, TimelinePayloadDepth::Detail);
        let TimelinePayload::UserMessage(local_message) = &local.payload else {
            panic!("expected user message");
        };
        assert_eq!(
            local_message.attachments[0].uri.as_deref(),
            Some(
                "file:///home/remote/.local/share/vibex/clipboard-attachments/clipboard-image-abc.png"
            )
        );

        // Remote summary replaces host-local image paths with inline markers and
        // populates inferred image MIME types, while keeping non-image paths intact.
        let remote = item.into_remote_summary();
        assert_eq!(remote.payload_depth, TimelinePayloadDepth::Summary);
        let TimelinePayload::UserMessage(remote_message) = &remote.payload else {
            panic!("expected user message");
        };
        assert_eq!(
            remote_message.attachments[0].uri.as_deref(),
            Some("vibex-inline-attachment://0")
        );
        assert_eq!(
            remote_message.attachments[0].mime_type.as_deref(),
            Some("image/png")
        );
        assert_eq!(
            remote_message.attachments[1].uri.as_deref(),
            Some("vibex-inline-attachment://1")
        );
        assert_eq!(
            remote_message.attachments[1].mime_type.as_deref(),
            Some("image/webp")
        );
        assert_eq!(
            remote_message.attachments[2].uri.as_deref(),
            Some("file:///home/remote/repo/src/main.rs")
        );
    }

    #[test]
    fn a_payload_with_nothing_to_withhold_stays_complete() {
        // Messages carry no tool detail, so marking them incomplete would make
        // a reader fetch detail that does not exist and hide the fact that the
        // item is already whole.
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Agent,
            kind: TimelineItemKind::AgentMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
        };
        let summarized = item.into_summary();
        assert!(summarized.has_complete_payload());
        assert_eq!(summarized.payload_depth, TimelinePayloadDepth::Detail);
    }

    #[test]
    fn a_one_sided_file_change_still_gets_a_rendered_patch() {
        // Storing patches instead of snapshots must not lose the content of a
        // file an Agent created: there is no diff to compute against nothing,
        // so the patch is synthesized from the side that exists.
        let created = FileOperationPayload {
            operation: FileOperationKind::Write,
            path: "src/new.rs".into(),
            summary: "Created src/new.rs".into(),
            old_text: None,
            new_text: Some("fn main() {}\n".into()),
            patch: None,
            raw_extension: None,
        };
        let patch = created.canonical_patch().expect("a creation renders");
        assert!(patch.text.contains("+fn main() {}"), "{}", patch.text);

        let deleted = FileOperationPayload {
            operation: FileOperationKind::Delete,
            path: "src/old.rs".into(),
            summary: "Deleted src/old.rs".into(),
            old_text: Some("fn gone() {}\n".into()),
            new_text: None,
            patch: None,
            raw_extension: None,
        };
        let patch = deleted.canonical_patch().expect("a deletion renders");
        assert!(patch.text.contains("-fn gone() {}"), "{}", patch.text);

        let untouched = FileOperationPayload {
            operation: FileOperationKind::Edit,
            path: "src/same.rs".into(),
            summary: "Read src/same.rs".into(),
            old_text: None,
            new_text: None,
            patch: None,
            raw_extension: None,
        };
        assert!(untouched.canonical_patch().is_none());
    }

    #[test]
    fn latest_turn_normal_end_requires_an_explicit_final_agent_message() {
        let session_id = VibexSessionId::new();
        let system_notice = completion_item(
            &session_id,
            1,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: "runtime ready".into(),
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(std::slice::from_ref(&system_notice)),
            None
        );

        let user_message = completion_item(
            &session_id,
            2,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "finish the task".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let commentary = completion_item(
            &session_id,
            3,
            TimelineSource::Agent,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "still working".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::Commentary),
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[
                system_notice.clone(),
                user_message.clone(),
                commentary.clone(),
            ]),
            Some(false)
        );

        let final_message = completion_item(
            &session_id,
            4,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[
                system_notice,
                user_message,
                commentary,
                final_message.clone(),
            ]),
            Some(true)
        );

        let error = completion_item(
            &session_id,
            5,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "turn_stopped".into(),
                message: "stopped".into(),
                recoverable: true,
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[final_message.clone(), error.clone()]),
            Some(false)
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[error, final_message.clone()]),
            Some(true)
        );

        let trailing_delta = completion_item(
            &session_id,
            6,
            TimelineSource::Agent,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "more work".into(),
                chunk_index: 1,
                phase: Some(AgentMessagePhase::Commentary),
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[final_message, trailing_delta]),
            Some(false)
        );
    }

    #[test]
    fn retry_progress_is_not_a_turn_boundary_but_exhaustion_can_require_continuation() {
        let session_id = VibexSessionId::new();
        let user = completion_item(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "try again".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let retry = completion_item(
            &session_id,
            2,
            TimelineSource::Provider,
            TimelinePayload::Retry(AgentRetryPayload {
                kind: RetryKind::ModelRequest,
                phase: RetryPhase::Started,
                attempt: Some(1),
                max_attempts: Some(3),
                delay_ms: None,
                reason: None,
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[user.clone(), retry.clone()]),
            Some(false)
        );

        let mut terminal_error = completion_item(
            &session_id,
            3,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "provider_retry_exhausted".into(),
                message: "retry budget exhausted".into(),
                recoverable: true,
            }),
        );
        terminal_error.provider_correlation_id = None;
        assert_eq!(
            latest_timeline_turn_ended_normally(&[user, retry, terminal_error]),
            Some(false)
        );

        let exhausted = completion_item(
            &session_id,
            4,
            TimelineSource::Provider,
            TimelinePayload::Retry(AgentRetryPayload {
                kind: RetryKind::ModelRequest,
                phase: RetryPhase::Exhausted,
                attempt: Some(3),
                max_attempts: Some(3),
                delay_ms: None,
                reason: Some("retry budget exhausted".to_string()),
            }),
        );
        let late_final = completion_item(
            &session_id,
            5,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "late synthetic completion".to_string(),
                is_final: true,
            }),
        );
        assert_eq!(
            latest_timeline_turn_ended_normally(&[
                completion_item(
                    &session_id,
                    1,
                    TimelineSource::User,
                    TimelinePayload::UserMessage(UserMessagePayload {
                        text: "try again".into(),
                        attachments: Vec::new(),
                        ..Default::default()
                    }),
                ),
                exhausted,
                late_final,
            ]),
            Some(false)
        );
    }

    #[test]
    fn latest_timeline_turn_was_explicitly_cancelled_distinguishes_cancel_from_abnormal_stop() {
        let session_id = VibexSessionId::new();
        let user = completion_item(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "investigate race".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let partial = completion_item(
            &session_id,
            2,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "working on it".into(),
                is_final: false,
            }),
        );
        let cancelled_notice = completion_item(
            &session_id,
            3,
            TimelineSource::Provider,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: "ACP turn stopped: cancelled".into(),
            }),
        );

        let cancelled_turn = [user.clone(), partial.clone(), cancelled_notice.clone()];
        assert_eq!(
            latest_timeline_turn_ended_normally(&cancelled_turn),
            Some(false)
        );
        assert!(latest_timeline_turn_was_explicitly_cancelled(
            &cancelled_turn
        ));

        let canceled_variant = completion_item(
            &session_id,
            3,
            TimelineSource::Provider,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: "ACP turn stopped: Canceled".into(),
            }),
        );
        assert!(latest_timeline_turn_was_explicitly_cancelled(&[
            user.clone(),
            canceled_variant,
        ]));

        let interrupted_error = completion_item(
            &session_id,
            3,
            TimelineSource::System,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "agent_turn_interrupted".into(),
                message: "turn interrupted".into(),
                recoverable: true,
            }),
        );
        assert!(latest_timeline_turn_was_explicitly_cancelled(&[
            user.clone(),
            interrupted_error,
        ]));

        let max_tokens_notice = completion_item(
            &session_id,
            3,
            TimelineSource::Provider,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Warning,
                message: "ACP turn stopped: max_tokens".into(),
            }),
        );
        assert!(!latest_timeline_turn_was_explicitly_cancelled(&[
            user.clone(),
            partial.clone(),
            max_tokens_notice,
        ]));

        // If a user manually continues after cancellation and the resumed attempt
        // later fails abnormally, auto-continue should be allowed again.
        let resumed_error = completion_item(
            &session_id,
            4,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "provider_disconnected".into(),
                message: "connection reset".into(),
                recoverable: true,
            }),
        );
        assert!(!latest_timeline_turn_was_explicitly_cancelled(&[
            user.clone(),
            partial.clone(),
            cancelled_notice.clone(),
            resumed_error,
        ]));

        // A completed turn is not considered cancelled even if an earlier notice existed.
        let final_message = completion_item(
            &session_id,
            5,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "all done".into(),
                is_final: true,
            }),
        );
        assert!(!latest_timeline_turn_was_explicitly_cancelled(&[
            user,
            partial,
            cancelled_notice,
            final_message,
        ]));
    }

    #[test]
    fn latest_timeline_turn_blocks_auto_continue_for_terminal_and_non_recoverable_errors() {
        let session_id = VibexSessionId::new();
        let user = completion_item(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "keep going".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let fence_error_recoverable_legacy = completion_item(
            &session_id,
            2,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "turn_execution_identity_mismatch".into(),
                message: "ACP current attachment does not match the turn execution fence".into(),
                recoverable: true,
            }),
        );
        assert!(latest_timeline_turn_blocks_auto_continue(&[
            user.clone(),
            fence_error_recoverable_legacy.clone(),
        ]));
        assert_eq!(
            latest_timeline_turn_error_code(&[user.clone(), fence_error_recoverable_legacy]),
            Some("turn_execution_identity_mismatch")
        );

        let non_recoverable_error = completion_item(
            &session_id,
            2,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "custom_terminal_error".into(),
                message: "fatal".into(),
                recoverable: false,
            }),
        );
        assert!(latest_timeline_turn_blocks_auto_continue(&[
            user.clone(),
            non_recoverable_error,
        ]));

        let transient_error = completion_item(
            &session_id,
            2,
            TimelineSource::Provider,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "provider_disconnected".into(),
                message: "connection reset".into(),
                recoverable: true,
            }),
        );
        assert!(!latest_timeline_turn_blocks_auto_continue(&[
            user.clone(),
            transient_error.clone(),
        ]));
        assert_eq!(
            latest_timeline_turn_error_code(&[user.clone(), transient_error]),
            Some("provider_disconnected")
        );

        let final_message = completion_item(
            &session_id,
            3,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
        );
        assert!(!latest_timeline_turn_blocks_auto_continue(&[
            user.clone(),
            final_message.clone(),
        ]));
        assert_eq!(
            latest_timeline_turn_error_code(&[user, final_message]),
            None
        );
    }

    #[test]
    fn system_notice_identifies_context_compaction() {
        let notice = |message: &str| SystemNoticePayload {
            level: SystemNoticeLevel::Info,
            message: message.into(),
        };

        assert!(notice("*Context compacted").is_context_compaction());
        assert!(notice("Context window compacted.").is_context_compaction());
        assert!(!notice("ACP agent switched to mode default").is_context_compaction());
    }

    #[test]
    fn runtime_startup_notices_are_recognizable_by_their_wording() {
        // The exact sentences the runtime writes, because the predicate is the
        // only thing a client can hide them by: a rewording that moves one and
        // not the other puts a turn the reader never took back on the timeline.
        assert_eq!(SESSION_INITIALIZING_NOTICE, "Agent session is initializing");
        assert_eq!(
            turn_startup_notice("ACP", Some("2 MCP servers")),
            "Starting ACP agent runtime; preparing context with 2 MCP servers; waiting for first response..."
        );
        assert_eq!(
            turn_startup_notice("Claude", None),
            "Starting Claude agent runtime; waiting for first response..."
        );

        assert!(is_runtime_startup_message(SESSION_INITIALIZING_NOTICE));
        assert!(is_runtime_startup_message(&turn_startup_notice(
            "ACP",
            Some("2 MCP servers and 1 skill/prompt")
        )));
        assert!(is_runtime_startup_message(&turn_startup_notice(
            "Codex", None
        )));

        // Everything else stays: the notices a reader does need to see, and
        // text that merely shares a word with the startup pair.
        for message in [
            "Context compacted",
            "Imported 3 local sessions as read-only",
            "Ignored unsupported ACP event kind: foo",
            "Starting a new turn without a runtime",
            "The runtime is waiting for first response...",
        ] {
            assert!(
                !is_runtime_startup_message(message),
                "{message} was classified as startup"
            );
        }

        let notice = SystemNoticePayload {
            level: SystemNoticeLevel::Info,
            message: turn_startup_notice("ACP", None),
        };
        assert!(notice.is_runtime_startup());
        assert!(!notice.is_context_compaction());
    }

    fn sample_turn_attribution() -> TurnExecutionAttribution {
        TurnExecutionAttribution::new(
            AgentId::parse("codex").unwrap(),
            RuntimeAuthSource::provider_profile(ProviderProfileId::parse("provider_work").unwrap()),
            RuntimeModelSelection::explicit("gpt-5"),
            Some("gpt-5".to_string()),
            RuntimeBindingId::parse("binding_current").unwrap(),
            7,
            "Codex",
            "OpenAI work",
            "GPT-5",
        )
        .unwrap()
    }

    #[test]
    fn turn_attribution_bounds_and_revalidates_deserialization() {
        let long = "x".repeat(TURN_ATTRIBUTION_LABEL_LIMIT * 2);
        let attribution = TurnExecutionAttribution::new(
            AgentId::parse("codex").unwrap(),
            RuntimeAuthSource::provider_profile(ProviderProfileId::parse("provider_work").unwrap()),
            RuntimeModelSelection::explicit("gpt-5"),
            Some("gpt-5".to_string()),
            RuntimeBindingId::parse("binding_current").unwrap(),
            7,
            long.clone(),
            long.clone(),
            long,
        )
        .unwrap();
        assert!(attribution.agent_label.len() <= TURN_ATTRIBUTION_LABEL_LIMIT);
        assert!(attribution.auth_source_label.len() <= TURN_ATTRIBUTION_LABEL_LIMIT);
        assert!(attribution.model_label.len() <= TURN_ATTRIBUTION_LABEL_LIMIT);

        let encoded = serde_json::to_value(sample_turn_attribution()).unwrap();
        assert_eq!(
            serde_json::from_value::<TurnExecutionAttribution>(encoded).unwrap(),
            sample_turn_attribution()
        );
        let invalid = serde_json::json!({
            "agentId": "codex",
            "providerProfileId": "provider_work",
            "modelId": "gpt-5",
            "bindingId": "binding_current",
            "activationGeneration": -1,
            "agentLabel": "Codex",
            "providerProfileLabel": "OpenAI work",
            "modelLabel": "GPT-5"
        });
        assert!(serde_json::from_value::<TurnExecutionAttribution>(invalid).is_err());
    }

    #[test]
    fn timeline_item_exposes_only_safe_turn_attribution_view() {
        let attribution = sample_turn_attribution();
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Agent,
            kind: TimelineItemKind::AgentMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: Some(attribution.view()),
            payload_depth: crate::TimelinePayloadDepth::Detail,
            payload: TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "done".to_string(),
                is_final: true,
            }),
        };
        let encoded = serde_json::to_string(&item).unwrap();
        assert!(encoded.contains("executionAttribution"));
        assert!(!encoded.contains("binding_current"));
        assert!(!encoded.contains("activationGeneration"));

        let mut legacy = serde_json::to_value(&item).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("executionAttribution");
        let decoded: TimelineItem = serde_json::from_value(legacy).unwrap();
        assert_eq!(decoded.execution_attribution, None);
    }

    #[test]
    fn agent_message_delta_phase_is_optional_and_uses_provider_neutral_values() {
        let final_answer = AgentMessageDeltaPayload {
            text_delta: "done".to_string(),
            chunk_index: 0,
            phase: Some(AgentMessagePhase::FinalAnswer),
        };
        assert_eq!(
            serde_json::to_value(&final_answer).unwrap(),
            serde_json::json!({
                "textDelta": "done",
                "chunkIndex": 0,
                "phase": "final_answer"
            })
        );

        let legacy: AgentMessageDeltaPayload = serde_json::from_value(serde_json::json!({
            "textDelta": "legacy",
            "chunkIndex": 1
        }))
        .unwrap();
        assert_eq!(legacy.phase, None);
    }

    #[test]
    fn raw_extension_preserves_content_bounds_and_revalidates_deserialization() {
        let long = "x".repeat(RAW_EVENT_TEXT_LIMIT * 2);
        let output = AgentEventRawOutput::new(AgentEventRawOutputMode::Append, long.clone()).0;
        let extension = AgentEventRawExtension::new(
            vec![AgentEventContentBlock::new("text", long.clone()).0; RAW_EVENT_ITEM_LIMIT + 2],
            Some("/home/alice/repo sk-secret-value".to_string()),
            Some(output),
            vec![
                AgentEventLocation::new("/Users/alice/repo/src/lib.rs", Some(1), Some(2)).0;
                RAW_EVENT_ITEM_LIMIT + 2
            ],
            BTreeMap::from([
                ("safe".to_string(), long),
                ("apiToken".to_string(), "secret-value".to_string()),
            ]),
            false,
        );
        assert!(extension.truncated);
        assert_eq!(extension.content_blocks.len(), RAW_EVENT_ITEM_LIMIT);
        assert_eq!(extension.locations.len(), RAW_EVENT_ITEM_LIMIT);
        assert_eq!(
            extension.meta.get("apiToken").map(String::as_str),
            Some("secret-value")
        );
        let encoded = serde_json::to_string(&extension).unwrap();
        assert!(encoded.contains("alice"));
        assert!(encoded.contains("secret-value"));
        let decoded: AgentEventRawExtension = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, extension);
        let debug = format!("{extension:?}");
        assert!(!debug.contains("alice"));
        assert!(!debug.contains("secret-value"));

        let meta_only = AgentEventRawExtension::new(
            Vec::new(),
            None,
            None,
            Vec::new(),
            BTreeMap::from([(String::from("apiToken"), String::from("secret-value"))]),
            false,
        );
        assert!(!meta_only.truncated);
        assert!(!meta_only.is_empty());
        let unsupported_schema = serde_json::json!({
            "schemaVersion": 2,
            "contentBlocks": [],
            "locations": [],
            "meta": {},
            "truncated": false
        });
        assert!(serde_json::from_value::<AgentEventRawExtension>(unsupported_schema).is_err());
    }

    #[test]
    fn full_detail_rides_beside_the_row_text_and_readers_prefer_the_display_output() {
        let long = "o".repeat(RAW_EVENT_TEXT_LIMIT * 3);
        let extension = AgentEventRawExtension::new(
            Vec::new(),
            Some("{}".to_string()),
            Some(AgentEventRawOutput::new(AgentEventRawOutputMode::Snapshot, long.clone()).0),
            Vec::new(),
            BTreeMap::new(),
            false,
        )
        .with_display_output(Some("clean".to_string()))
        .with_full_detail(Some(AgentEventFullDetail::new(
            None,
            Some(long.clone()),
            Some(format!("clean {long}")),
            Vec::new(),
            false,
        )));
        assert!(extension.raw_output.as_ref().unwrap().text.len() <= RAW_EVENT_TEXT_LIMIT);
        assert_eq!(
            extension.reader_output(),
            Some(format!("clean {long}").as_str())
        );

        // The detail survives the wire to a reader that asked for it.
        let json = serde_json::to_value(&extension).unwrap();
        let back: AgentEventRawExtension = serde_json::from_value(json).unwrap();
        assert_eq!(back, extension);

        // Storage takes it out and leaves the marker; a summary keeps neither text.
        let mut stored = extension.clone();
        assert!(stored.take_full_detail().is_some());
        assert!(stored.has_full_detail && stored.full_detail.is_none());
        assert_eq!(stored.reader_output(), Some("clean"));
        let summary = stored.clone().into_summary();
        assert!(summary.display_output.is_none());
        assert!(stored.carries_tool_detail());

        // A row written before these fields existed still reads.
        let legacy: AgentEventRawExtension = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "rawOutput": { "mode": "snapshot", "text": "ok" }
        }))
        .unwrap();
        assert_eq!(legacy.reader_output(), Some("ok"));
        assert!(!legacy.has_full_detail);
        // And it serializes without them, so an older reader sees no change.
        let legacy_json = serde_json::to_string(&legacy).unwrap();
        assert!(!legacy_json.contains("displayOutput"));
        assert!(!legacy_json.contains("fullDetail"));
        assert!(!legacy_json.contains("hasFullDetail"));
    }

    #[test]
    fn full_detail_keeps_within_its_total_limit_and_says_it_cut() {
        let side = "d".repeat(FULL_DETAIL_TEXT_LIMIT);
        let diffs = |count: usize| {
            (0..count)
                .map(|index| {
                    AgentEventFileDiff::new(format!("/w/{index}.rs"), None, side.clone()).0
                })
                .collect::<Vec<_>>()
        };
        let detail = AgentEventFullDetail::new(None, Some(side.clone()), None, diffs(10), false);
        assert!(detail.truncated);
        assert!(detail.text_bytes() <= FULL_DETAIL_TOTAL_LIMIT);
        assert_eq!(detail.raw_output.as_deref(), Some(side.as_str()));
        assert_eq!(detail.diffs.len(), 6, "the diffs that fit stay, in order");
        assert_eq!(detail.diffs[0].path, "/w/0.rs");

        let fits = AgentEventFullDetail::new(None, None, None, diffs(7), false);
        assert!(!fits.truncated);
        assert_eq!(fits.diffs.len(), 7);

        // Each side fits; folded together they would not.
        let mut merged = AgentEventFullDetail::new(
            Some(side.clone()),
            Some(side.clone()),
            None,
            Vec::new(),
            false,
        );
        merged.merge(fits);
        assert!(merged.truncated);
        assert!(merged.text_bytes() <= FULL_DETAIL_TOTAL_LIMIT);
        assert_eq!(merged.diffs.len(), 5);
    }

    #[test]
    fn full_detail_bounds_each_text_and_merges_newer_fields_only() {
        let huge = "h".repeat(FULL_DETAIL_TEXT_LIMIT + 10);
        let mut detail =
            AgentEventFullDetail::new(Some(huge), Some("out".into()), None, Vec::new(), false);
        assert!(detail.truncated);
        assert!(detail.raw_input.as_ref().unwrap().len() <= FULL_DETAIL_TEXT_LIMIT);
        let diff = AgentEventFileDiff::new("/a", None, "new").0;
        detail.merge(AgentEventFullDetail::new(
            None,
            None,
            None,
            vec![diff],
            false,
        ));
        assert_eq!(detail.raw_output.as_deref(), Some("out"));
        assert_eq!(detail.diffs.len(), 1);
    }

    #[test]
    fn raw_extension_preserves_sensitive_output_and_utf8_bounds_round_trip() {
        let sensitive = AgentEventRawExtension::new(
            Vec::new(),
            None,
            Some(
                AgentEventRawOutput::new(
                    AgentEventRawOutputMode::Snapshot,
                    "Authorization: Bearer secret-value",
                )
                .0,
            ),
            Vec::new(),
            BTreeMap::new(),
            false,
        );
        let encoded = serde_json::to_string(&sensitive).unwrap();
        assert!(encoded.contains("secret-value"));
        let decoded: AgentEventRawExtension = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, sensitive);
        assert!(!decoded.truncated);

        let unicode = "界".repeat(RAW_EVENT_TEXT_LIMIT);
        let extension = AgentEventRawExtension::new(
            vec![AgentEventContentBlock::new("text", unicode.clone()).0],
            Some(unicode.clone()),
            Some(AgentEventRawOutput::new(AgentEventRawOutputMode::Append, unicode).0),
            Vec::new(),
            BTreeMap::new(),
            false,
        );
        assert!(extension.raw_input.as_ref().unwrap().len() <= RAW_EVENT_TEXT_LIMIT);
        assert!(extension.raw_output.as_ref().unwrap().text.len() <= RAW_EVENT_TEXT_LIMIT);
        assert!(extension.content_blocks[0].summary.len() <= RAW_EVENT_SUMMARY_LIMIT);
        let encoded = serde_json::to_string(&extension).unwrap();
        let decoded: AgentEventRawExtension = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, extension);
    }

    #[test]
    fn raw_extension_preserves_cross_platform_private_paths() {
        let extension = AgentEventRawExtension::new(
            Vec::new(),
            Some(r#"{"cwd":"C:\\Users\\alice\\private-repo"}"#.to_string()),
            Some(
                AgentEventRawOutput::new(
                    AgentEventRawOutputMode::Snapshot,
                    r#"wrote C:\Users\alice\private-repo\src\lib.rs"#,
                )
                .0,
            ),
            vec![
                AgentEventLocation::new(r#"C:\Users\alice\private-repo\src\lib.rs"#, Some(1), None)
                    .0,
            ],
            BTreeMap::new(),
            false,
        );
        let encoded = serde_json::to_string(&extension).unwrap();
        assert!(encoded.contains("alice"));
        assert!(encoded.contains(r#"C:\\Users\\alice\\private-repo"#));
    }

    #[test]
    fn absent_raw_extension_preserves_legacy_tool_json() {
        let payload = ToolCallPayload {
            tool_call_id: "tool-safe".to_string(),
            tool_name: "lookup".to_string(),
            status: ToolCallStatus::Completed,
            summary: "done".to_string(),
            input_summary: None,
            output_summary: None,
            raw_extension: None,
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert!(json.get("rawExtension").is_none());
        let legacy: ToolCallPayload = serde_json::from_value(serde_json::json!({
            "toolCallId": "tool-safe",
            "toolName": "lookup",
            "status": "completed",
            "summary": "done",
            "inputSummary": null,
            "outputSummary": null
        }))
        .unwrap();
        assert_eq!(legacy.raw_extension, None);
    }

    #[test]
    fn file_operation_patch_is_versioned_and_legacy_snapshots_remain_compatible() {
        let old_text = (0..200)
            .map(|index| format!("line-{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let new_text = old_text.replace("line-100", "line-100-edited");
        let operation = FileOperationPayload {
            operation: FileOperationKind::Edit,
            path: "src/lib.rs".to_string(),
            summary: "Edited src/lib.rs".to_string(),
            old_text: Some(old_text),
            new_text: Some(new_text),
            patch: None,
            raw_extension: None,
        };
        let patch = operation.generated_patch().expect("generated patch");
        assert_eq!(patch.format, FileOperationPatchFormat::UnifiedDiffV1);
        assert!(patch.text.contains("@@"));
        assert!(patch.text.contains("-line-100"));
        assert!(patch.text.contains("+line-100-edited"));

        let legacy: FileOperationPayload = serde_json::from_value(serde_json::json!({
            "operation": "edit",
            "path": "src/lib.rs",
            "summary": "legacy",
            "oldText": "before",
            "newText": "after"
        }))
        .unwrap();
        assert_eq!(legacy.old_text.as_deref(), Some("before"));
        assert_eq!(legacy.new_text.as_deref(), Some("after"));
        assert_eq!(legacy.patch, None);
    }

    #[test]
    fn advanced_timeline_variants_have_stable_kinds() {
        let variants = [
            TimelinePayload::WebSearch(WebSearchPayload {
                query: "rust".to_string(),
                status: ToolCallStatus::Completed,
                result_summary: None,
                raw_extension: None,
            }),
            TimelinePayload::TodoUpdate(TodoUpdatePayload {
                title: "todo".to_string(),
                items: Vec::new(),
                raw_extension: None,
            }),
            TimelinePayload::Collaboration(CollaborationPayload {
                action: "spawn_agent".to_string(),
                status: ToolCallStatus::Completed,
                summary: "done".to_string(),
                agent_label: None,
                delegation_id: None,
                child_session_id: None,
                raw_extension: None,
            }),
            TimelinePayload::ImageGeneration(ImageGenerationPayload {
                status: ToolCallStatus::Completed,
                summary: "image".to_string(),
                mime_type: Some("image/png".to_string()),
                image_reference: None,
                raw_extension: None,
            }),
        ];
        assert_eq!(
            variants.map(|payload| payload.kind()),
            [
                TimelineItemKind::WebSearch,
                TimelineItemKind::TodoUpdate,
                TimelineItemKind::Collaboration,
                TimelineItemKind::ImageGeneration,
            ]
        );
    }

    #[test]
    fn retry_payload_round_trips_with_optional_progress_fields() {
        let payload = TimelinePayload::Retry(AgentRetryPayload {
            kind: RetryKind::ModelRequest,
            phase: RetryPhase::Started,
            attempt: Some(2),
            max_attempts: Some(5),
            delay_ms: Some(4_000),
            reason: Some("provider returned 503".to_string()),
        });
        let encoded = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "type": "retry",
                "data": {
                    "kind": "model_request",
                    "phase": "started",
                    "attempt": 2,
                    "maxAttempts": 5,
                    "delayMs": 4000,
                    "reason": "provider returned 503"
                }
            })
        );
        assert_eq!(
            serde_json::from_value::<TimelinePayload>(encoded).unwrap(),
            payload
        );

        let sparse = serde_json::json!({
            "type": "retry",
            "data": {"kind": "unknown", "phase": "exhausted"}
        });
        let decoded = serde_json::from_value::<TimelinePayload>(sparse).unwrap();
        assert_eq!(
            decoded,
            TimelinePayload::Retry(AgentRetryPayload {
                kind: RetryKind::Unknown,
                phase: RetryPhase::Exhausted,
                attempt: None,
                max_attempts: None,
                delay_ms: None,
                reason: None,
            })
        );
    }

    #[test]
    fn data_uri_prefix_helpers_are_case_insensitive_and_utf8_safe() {
        assert!(is_data_uri("data:image/png;base64,AAAA"));
        assert!(is_data_uri("  DATA:text/plain;base64,QQ== "));
        assert!(!is_data_uri("file:///tmp/a.png"));
        assert!(!is_data_uri("中文路径/截图.png"));
        assert!(!is_data_uri(""));

        assert!(is_data_image_uri("data:image/png;base64,AAAA"));
        assert!(is_data_image_uri("  DATA:Image/WebP;base64,AAAA "));
        assert!(!is_data_image_uri("data:text/plain;base64,AAAA"));
        assert!(!is_data_image_uri("中文路径/图片文件.png"));

        let unlabeled_data_img = MessageAttachment {
            label: String::new(),
            mime_type: None,
            uri: Some("  DATA:Image/PNG;base64,AAAA".to_string()),
            inline_text_offset: None,
        };
        assert_eq!(unlabeled_data_img.display_label(), "Image");

        let utf8_path_att = MessageAttachment {
            label: "中文.png".to_string(),
            mime_type: None,
            uri: Some("中文路径/截图.png".to_string()),
            inline_text_offset: None,
        };
        assert_eq!(host_local_image_attachment_mime(&utf8_path_att), None);
    }

    #[test]
    fn tool_call_into_summary_strips_image_content_blocks_while_preserving_read_reference() {
        let session = VibexSessionId::new();
        let large_base64 = "A".repeat(128 * 1024);
        let (image_block, sanitized) =
            AgentEventContentBlock::image_base64("shot.png", "image/png", large_base64.clone());
        assert!(!sanitized);
        assert!(image_block.is_image_block());
        assert!(image_block.has_inline_image_payload());
        assert!(image_block.estimated_inline_media_raw_bytes() >= 90 * 1024);

        // Round-trip serde preserves media fields and stays backwards compatible
        // with legacy blocks that omit them.
        let encoded = serde_json::to_string(&image_block).expect("serialize image block");
        let decoded: AgentEventContentBlock =
            serde_json::from_str(&encoded).expect("deserialize image block");
        assert_eq!(decoded, image_block);
        let legacy: AgentEventContentBlock =
            serde_json::from_str(r#"{"blockType":"text","summary":"hello"}"#)
                .expect("deserialize legacy block");
        assert_eq!(legacy.block_type, "text");
        assert_eq!(legacy.summary, "hello");
        assert_eq!(legacy.mime_type, None);
        assert_eq!(legacy.data, None);
        assert_eq!(legacy.uri, None);

        // Oversized inline data is rejected cleanly rather than truncated mid-base64.
        let (oversized, was_sanitized) = AgentEventContentBlock::image_base64(
            "huge.png",
            "image/png",
            "B".repeat(RAW_EVENT_MEDIA_DATA_LIMIT + 16),
        );
        assert!(was_sanitized);
        assert_eq!(oversized.data, None);
        assert!(!oversized.has_inline_image_payload());

        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: session,
            sequence: 7,
            timestamp_ms: 7_000,
            source: TimelineSource::Agent,
            kind: TimelineItemKind::ToolCall,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::ToolCall(ToolCallPayload {
                tool_call_id: "read-img-1".into(),
                tool_name: "read".into(),
                status: ToolCallStatus::Completed,
                summary: "Read shots/ui.png".into(),
                input_summary: Some(r#"{"file_path":"shots/ui.png"}"#.into()),
                output_summary: None,
                raw_extension: Some(AgentEventRawExtension::new(
                    vec![image_block],
                    Some(r#"{"file_path":"shots/ui.png"}"#.into()),
                    None,
                    vec![AgentEventLocation::new("shots/ui.png", None, None).0],
                    BTreeMap::new(),
                    false,
                )),
            }),
        };

        let full_bytes = item.payload.approximate_bytes();
        assert!(full_bytes > large_base64.len());

        let summary = item.clone().into_summary();
        assert_eq!(summary.payload_depth, TimelinePayloadDepth::Summary);
        assert!(summary.payload.approximate_bytes() < 2_048);
        let TimelinePayload::ToolCall(summary_tool) = &summary.payload else {
            panic!("expected ToolCall");
        };
        assert!(
            summary_tool
                .raw_extension
                .as_ref()
                .expect("raw_extension kept")
                .content_blocks
                .is_empty(),
            "into_summary() must clear ToolCall.raw_extension.content_blocks"
        );
        assert_eq!(
            timeline_payload_image_read_reference(&summary.payload).as_deref(),
            Some("shots/ui.png")
        );

        let remote_summary = item.into_remote_summary();
        assert_eq!(remote_summary.payload_depth, TimelinePayloadDepth::Summary);
        assert!(remote_summary.payload.approximate_bytes() < 2_048);
    }

    #[test]
    fn shared_image_read_path_helpers_match_desktop_rules() {
        let workspace = Some("/work/vibex");
        assert_eq!(
            resolve_local_image_read_path("../shots/a.png", workspace),
            Some((std::path::PathBuf::from("/work/shots/a.png"), "image/png"))
        );
        assert_eq!(
            resolve_local_image_read_path("file:///home/peat/chart.webp", None),
            Some((
                std::path::PathBuf::from("/home/peat/chart.webp"),
                "image/webp"
            ))
        );
        assert_eq!(
            resolve_local_image_read_path("https://example.com/shot.png", workspace),
            None
        );
        assert_eq!(
            resolve_local_image_read_path("data:image/png;base64,AAAA", workspace),
            None
        );
        assert_eq!(
            resolve_local_image_read_path("docs/pic.png", None),
            None,
            "relative paths require a workspace root to resolve on host"
        );
        assert_eq!(
            local_image_read_reference_mime("docs/pic.png"),
            Some("image/png"),
            "mobile can still identify relative image read references before host resolution"
        );
        assert_eq!(
            local_image_read_reference_mime("https://example.com/shot.png"),
            None
        );
        assert_eq!(
            strip_image_read_target_prefix("Viewed image /tmp/diagram.jpg"),
            "/tmp/diagram.jpg"
        );
    }

    #[test]
    fn pasted_text_attachments_decode_expand_and_summarize_for_remote() {
        use base64::Engine as _;

        let long_block = "line 1\nline 2\nline 3";
        let data_uri = format!(
            "data:{PASTED_TEXT_ATTACHMENT_MIME_TYPE};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(long_block.as_bytes())
        );
        let paste = MessageAttachment {
            label: "Pasted · 3 lines".to_string(),
            mime_type: Some(PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            uri: Some(data_uri.clone()),
            inline_text_offset: Some("请分析 ".encode_utf16().count() as u32),
        };
        let image = MessageAttachment {
            label: "shot.png".to_string(),
            mime_type: Some("image/png".to_string()),
            uri: Some("file:///home/user/shot.png".to_string()),
            inline_text_offset: None,
        };

        assert!(is_pasted_text_attachment(&paste));
        assert!(!is_pasted_text_attachment(&image));
        assert_eq!(
            read_pasted_text_attachment_content(&paste).as_deref(),
            Some(long_block)
        );
        assert_eq!(
            decode_data_pasted_text_uri(&data_uri).as_deref(),
            Some(long_block)
        );

        let (expanded, remaining) =
            expand_pasted_text_attachments("请分析 原因", &[paste.clone(), image.clone()]);
        assert_eq!(expanded, "请分析 line 1\nline 2\nline 3 原因");
        assert_eq!(remaining, vec![image]);

        // Standalone paste-only message expands verbatim with no extra whitespace.
        let standalone = MessageAttachment {
            inline_text_offset: Some(0),
            ..paste
        };
        let (expanded_only, remaining_only) = expand_pasted_text_attachments("", &[standalone]);
        assert_eq!(expanded_only, long_block);
        assert!(remaining_only.is_empty());

        // Host-local pasted text file is rewritten to an inline marker for remote summaries.
        let local_paste = MessageAttachment {
            label: "Pasted · 20 lines".to_string(),
            mime_type: Some(PASTED_TEXT_ATTACHMENT_MIME_TYPE.to_string()),
            uri: Some(
                "file:///home/remote/.vibex/clipboard-attachments/clipboard-paste-abc.txt"
                    .to_string(),
            ),
            inline_text_offset: Some(0),
        };
        assert_eq!(
            host_local_pasted_text_attachment_mime(&local_paste).as_deref(),
            Some(PASTED_TEXT_ATTACHMENT_MIME_TYPE)
        );
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 0,
            source: TimelineSource::User,
            kind: TimelineItemKind::UserMessage,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload: TimelinePayload::UserMessage(UserMessagePayload {
                text: String::new(),
                attachments: vec![local_paste],
                ..Default::default()
            }),
        };
        let remote_summary = item.into_remote_summary();
        assert_eq!(remote_summary.payload_depth, TimelinePayloadDepth::Summary);
        let TimelinePayload::UserMessage(summary_msg) = remote_summary.payload else {
            panic!("expected UserMessage");
        };
        assert_eq!(
            summary_msg.attachments[0].uri.as_deref(),
            Some("vibex-inline-attachment://0")
        );
    }
}
