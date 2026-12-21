use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agent_config::AgentId;
use crate::ids::{
    CorrelationId, MessageSubmissionId, ProjectId, PromptId, ProviderProfileId, RequestId,
    RuntimeSwitchId, SkillId, TimelineItemId, VibexSessionId, WorkspaceId,
};
use crate::permission::{PermissionMode, PermissionResolution};
use crate::provider::{
    ProviderBindingMetadata, ProviderCapabilities, ProviderKind, ProviderSessionConfigOption,
    ProviderSessionConfigValue,
};
use crate::runtime::{MessageSubmissionStatus, SessionRuntimeSelection};
use crate::timeline::{MessageAttachment, TimelineItem, TimelinePage, UserMessageDelivery};
use crate::workspace::WorkspaceMode;

pub const MAX_MESSAGE_IDEMPOTENCY_KEY_LEN: usize = 256;
pub const MAX_AGENT_SESSION_TITLE_CHARS: usize = 120;
pub const MAX_ARCHIVED_SESSION_PAGE_SIZE: usize = 500;
pub const AGENT_ATTENTION_NOTIFICATION_TTL_MS: i64 = 15 * 60 * 1000;
pub const AGENT_TERMINAL_NOTIFICATION_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Normalize a user- or Agent-supplied session title at the shared contract
/// boundary. Titles are single-line display labels and must remain bounded
/// before they enter persistence or a client projection.
pub fn normalize_agent_session_title(value: &str) -> Option<String> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return None;
    }
    Some(
        normalized
            .chars()
            .take(MAX_AGENT_SESSION_TITLE_CHARS)
            .collect(),
    )
}

/// A built-in tool panel the runtime can inject into an Agent's sessions.
///
/// Both panels are on by default: the browser because the embedded browser is
/// part of the workbench, computer use because its own runtime-wide switch and
/// driver are what gate it. Per-Agent preferences therefore record the
/// deviations from "on", not the grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentBuiltinTool {
    /// The embedded browser's MCP tools.
    Browser,
    /// The computer-use MCP tools, plus the CLI environment for Agents that
    /// cannot receive MCP servers at all.
    Computer,
    /// The paired Android virtual-screen phone control MCP tools.
    Phone,
}

impl AgentBuiltinTool {
    pub const ALL: [Self; 3] = [Self::Browser, Self::Computer, Self::Phone];

    /// Whether the panel reaches an Agent the user never configured.
    pub const fn default_enabled(self) -> bool {
        true
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Computer => "computer",
            Self::Phone => "phone",
        }
    }
}

/// Which built-in tool panels each Agent receives.
///
/// Stored as the *disabled* Agents per panel so an untouched install carries
/// empty sets, and an Agent that appears later (a new catalog entry, a
/// custom ACP Agent) starts from the documented default instead of inheriting
/// whatever the last row of a persisted map happened to hold.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolPreferences {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    browser_disabled: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    computer_disabled: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    phone_disabled: BTreeSet<String>,
}

/// One session's answer for one built-in tool panel.
///
/// Three values rather than a boolean, because "the user never touched this
/// session" has to stay distinguishable from "the user explicitly turned it
/// on". Only that distinction lets a later change to the Agent default reach
/// the sessions that never overrode it while leaving the explicit answers
/// alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionToolChoice {
    /// Take whatever the Agent preference says, now and later.
    #[default]
    Inherit,
    On,
    Off,
}

impl SessionToolChoice {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// The built-in tool panels one logical session runs with.
///
/// Empty means every panel follows the Agent preference, which is what an
/// untouched session and every session created before this field existed
/// carries. A non-empty entry is a durable override: it survives restarts,
/// forks and later edits to the Agent card.
///
/// Keys are [`AgentBuiltinTool::as_str`] rather than the enum itself so the
/// shape stays readable to every client that speaks this protocol without
/// sharing the Rust enum's serde representation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionToolSettings {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: BTreeMap<String, SessionToolChoice>,
}

impl SessionToolSettings {
    /// The answer this session records for one panel, before defaults.
    pub fn choice(&self, tool: AgentBuiltinTool) -> SessionToolChoice {
        self.choices.get(tool.as_str()).copied().unwrap_or_default()
    }

    /// Records one panel's answer. `Inherit` removes the entry instead of
    /// storing a third value, so "reset to default" restores the empty map.
    pub fn set(&mut self, tool: AgentBuiltinTool, choice: SessionToolChoice) {
        match choice {
            SessionToolChoice::Inherit => {
                self.choices.remove(tool.as_str());
            }
            SessionToolChoice::On | SessionToolChoice::Off => {
                self.choices.insert(tool.as_str().to_string(), choice);
            }
        }
    }

    /// Whether every panel follows the Agent preference.
    pub fn is_inherit(&self) -> bool {
        self.choices.is_empty()
    }

    /// Drops entries this build does not know, so a newer client writing a
    /// panel this one has never heard of cannot make the map unbounded.
    pub fn normalize(&mut self) {
        self.choices.retain(|key, _| {
            AgentBuiltinTool::ALL
                .iter()
                .any(|tool| tool.as_str() == key)
        });
    }

    /// Resolves this session's answer against the Agent preference.
    ///
    /// This is the one place the two layers meet. The runtime asks it before
    /// injecting a panel, and the UI asks it before drawing a state, so a
    /// session can never claim a capability the runtime did not deliver.
    pub fn resolve(
        &self,
        defaults: &AgentToolPreferences,
        agent_id: &str,
    ) -> BTreeSet<AgentBuiltinTool> {
        AgentBuiltinTool::ALL
            .into_iter()
            .filter(|tool| match self.choice(*tool) {
                SessionToolChoice::Inherit => defaults.enabled(agent_id, *tool),
                SessionToolChoice::On => true,
                SessionToolChoice::Off => false,
            })
            .collect()
    }
}

/// One Agent's answer for one built-in tool panel, as a client records it.
///
/// The panels reach an Agent the user never configured, so the answer is stored
/// as the *disabled* set: a preference that is absent means the documented
/// default rather than whatever the last client happened to write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolPreferenceUpdateRequest {
    pub agent_id: AgentId,
    pub tool: AgentBuiltinTool,
    pub enabled: bool,
}

impl AgentToolPreferences {
    /// Whether one panel is on for one Agent.
    pub fn enabled(&self, agent_id: &str, tool: AgentBuiltinTool) -> bool {
        !self.disabled(agent_id, tool)
    }

    fn disabled(&self, agent_id: &str, tool: AgentBuiltinTool) -> bool {
        match tool {
            AgentBuiltinTool::Browser => self.browser_disabled.contains(agent_id),
            AgentBuiltinTool::Computer => self.computer_disabled.contains(agent_id),
            AgentBuiltinTool::Phone => self.phone_disabled.contains(agent_id),
        }
    }

    /// Records one Agent's answer for one panel.
    ///
    /// Agent ids are bounded the way every other id in the state file is;
    /// anything longer than a plausible id is dropped rather than stored.
    pub fn set_enabled(&mut self, agent_id: &str, tool: AgentBuiltinTool, enabled: bool) {
        let agent_id = agent_id.trim();
        if agent_id.is_empty() || agent_id.chars().count() > MAX_AGENT_ID_CHARS {
            return;
        }
        let disabled = match tool {
            AgentBuiltinTool::Browser => &mut self.browser_disabled,
            AgentBuiltinTool::Computer => &mut self.computer_disabled,
            AgentBuiltinTool::Phone => &mut self.phone_disabled,
        };
        if enabled {
            disabled.remove(agent_id);
        } else {
            disabled.insert(agent_id.to_string());
        }
    }

    /// Drops entries no longer worth carrying, so a corrupted or hand-edited
    /// state file cannot grow without bound.
    pub fn normalize(&mut self) {
        normalize_agent_id_set(&mut self.browser_disabled);
        normalize_agent_id_set(&mut self.computer_disabled);
        normalize_agent_id_set(&mut self.phone_disabled);
    }

    pub fn browser_disabled(&self) -> &BTreeSet<String> {
        &self.browser_disabled
    }

    pub fn computer_disabled(&self) -> &BTreeSet<String> {
        &self.computer_disabled
    }

    pub fn phone_disabled(&self) -> &BTreeSet<String> {
        &self.phone_disabled
    }
}

/// The longest Agent id a preference may name. Agent ids are slugs; this is a
/// guard against a corrupted file, not a catalog rule.
const MAX_AGENT_ID_CHARS: usize = 128;
/// The most Agents one panel's override set may name.
const MAX_AGENT_TOOL_OVERRIDES: usize = 512;

fn normalize_agent_id_set(ids: &mut BTreeSet<String>) {
    ids.retain(|id| {
        let trimmed = id.trim();
        !trimmed.is_empty() && trimmed.chars().count() <= MAX_AGENT_ID_CHARS
    });
    while ids.len() > MAX_AGENT_TOOL_OVERRIDES {
        let Some(last) = ids.iter().next_back().cloned() else {
            break;
        };
        ids.remove(&last);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSessionState {
    Initializing,
    Idle,
    Running,
    NeedsInput,
    Error,
    Closed,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "data",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AgentNotificationKind {
    ApprovalRequired { request_id: RequestId },
    InputRequired { request_id: RequestId },
    TurnCompleted,
    TurnFailed,
}

/// Privacy-bounded notification produced by the authoritative Agent runtime.
/// The locator is routing metadata only and must be resolved through an
/// authenticated backend before a client displays session details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentNotificationIntent {
    pub notification_id: String,
    pub source_event_id: TimelineItemId,
    pub session_id: VibexSessionId,
    pub kind: AgentNotificationKind,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub opaque_locator: String,
}

impl AgentNotificationIntent {
    pub fn approval_required(item: &TimelineItem, request_id: RequestId) -> Self {
        Self::new(
            format!(
                "approval.{}.{}",
                item.session_id.as_str(),
                request_id.as_str()
            ),
            item,
            AgentNotificationKind::ApprovalRequired { request_id },
            AGENT_ATTENTION_NOTIFICATION_TTL_MS,
        )
    }

    pub fn input_required(item: &TimelineItem, request_id: RequestId) -> Self {
        Self::new(
            format!("input.{}.{}", item.session_id.as_str(), request_id.as_str()),
            item,
            AgentNotificationKind::InputRequired { request_id },
            AGENT_ATTENTION_NOTIFICATION_TTL_MS,
        )
    }

    pub fn turn_completed(item: &TimelineItem) -> Self {
        Self::new(
            format!(
                "turn-completed.{}.{}",
                item.session_id.as_str(),
                item.id.as_str()
            ),
            item,
            AgentNotificationKind::TurnCompleted,
            AGENT_TERMINAL_NOTIFICATION_TTL_MS,
        )
    }

    pub fn turn_failed(item: &TimelineItem) -> Self {
        Self::new(
            format!(
                "turn-failed.{}.{}",
                item.session_id.as_str(),
                item.id.as_str()
            ),
            item,
            AgentNotificationKind::TurnFailed,
            AGENT_TERMINAL_NOTIFICATION_TTL_MS,
        )
    }

    fn new(
        notification_id: String,
        item: &TimelineItem,
        kind: AgentNotificationKind,
        ttl_ms: i64,
    ) -> Self {
        Self {
            notification_id,
            source_event_id: item.id.clone(),
            session_id: item.session_id.clone(),
            kind,
            created_at_ms: item.timestamp_ms,
            expires_at_ms: item.timestamp_ms.saturating_add(ttl_ms),
            opaque_locator: item.session_id.as_str().to_string(),
        }
    }
}

pub fn agent_session_turn_requires_continuation(
    state: AgentSessionState,
    latest_turn_ended_normally: Option<bool>,
) -> bool {
    match state {
        AgentSessionState::Error => latest_turn_ended_normally != Some(true),
        AgentSessionState::Idle => latest_turn_ended_normally == Some(false),
        AgentSessionState::Initializing
        | AgentSessionState::Running
        | AgentSessionState::NeedsInput
        | AgentSessionState::Closed
        | AgentSessionState::Archived => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSafety {
    pub permission_mode: PermissionMode,
    pub ask_on_risk: bool,
    pub bypass_all_permissions: bool,
}

impl AgentSessionSafety {
    pub const fn workspace_write_ask_on_risk() -> Self {
        Self {
            permission_mode: PermissionMode::WorkspaceWrite,
            ask_on_risk: true,
            bypass_all_permissions: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    pub id: VibexSessionId,
    pub title: String,
    pub project_id: ProjectId,
    pub workspace_id: WorkspaceId,
    pub workspace_root: String,
    pub workspace_mode: WorkspaceMode,
    /// Current Agent identity. Runtime Profile/Model state is exposed through
    /// `AgentSessionRuntimeSelectionState`, not duplicated on the session DTO.
    pub agent_id: AgentId,
    pub state: AgentSessionState,
    pub safety: AgentSessionSafety,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// Timestamp of the latest persisted timeline item. This is independent
    /// from `updated_at_ms`, which also changes for session state and metadata.
    #[serde(default)]
    pub last_message_at_ms: i64,
    pub archived_at_ms: Option<i64>,
    pub deleted_at_ms: Option<i64>,
    /// Which built-in tool panels this session runs with.
    ///
    /// Recorded once when the session is created and never rewritten by an
    /// edit to the Agent card: the card is the default, this is the fact.
    /// Empty follows the Agent preference.
    #[serde(default, skip_serializing_if = "SessionToolSettings::is_inherit")]
    pub tools: SessionToolSettings,
    /// How this session reaches its Agent.
    ///
    /// Absent on rows that predate the field, which are all ACP sessions.
    #[serde(default)]
    pub transport: crate::terminal::SessionTransport,
    /// What Vibex can currently observe about a terminal-mode Agent.
    ///
    /// `None` for every ACP session, so their serialized shape does not change.
    /// Boxed because this DTO travels through the session and poll channels and
    /// is cloned per client: the facts add four options and three timestamps,
    /// and paying for them in every ACP session would grow the channels for a
    /// field those sessions never read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<Box<crate::terminal::TerminalSessionFacts>>,
}

/// One page of archived top-level sessions along with total count metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedSessionPage {
    pub sessions: Vec<AgentSession>,
    pub total_count: usize,
    pub has_more: bool,
}

impl AgentSession {
    /// Whether the Agent owns its own interface inside a PTY.
    pub fn is_terminal(&self) -> bool {
        self.transport.is_terminal()
    }

    /// The Agent's activity, when this session is observed through a terminal.
    ///
    /// `None` for an ACP session, and for a terminal session whose first
    /// observation has not landed yet — an absent reading is not the same as a
    /// reading of `Idle`.
    pub fn terminal_activity(&self) -> Option<crate::terminal::TerminalActivity> {
        self.terminal
            .as_ref()
            .filter(|_| self.is_terminal())
            .map(|facts| facts.activity)
    }

    /// The state a list should show for this session.
    ///
    /// A terminal session's persisted state only answers "is this session
    /// open"; the observation of the Agent inside its PTY answers the question
    /// a list actually asks — is it working, is it parked on the reader, has it
    /// settled. Every surface folds that observation in here rather than each
    /// answering it, so a sidebar row, a workspace aggregate, a tab and a phone
    /// list cannot disagree about the same session.
    ///
    /// `Unknown` keeps the lifecycle state instead of inventing `Idle`: an
    /// unobserved session is not a resting one. A failed launch keeps `Error`
    /// for the same reason — that is not an observation.
    pub fn display_state(&self) -> AgentSessionState {
        match self.terminal_activity() {
            Some(crate::terminal::TerminalActivity::Working) => AgentSessionState::Running,
            Some(crate::terminal::TerminalActivity::Waiting) => AgentSessionState::NeedsInput,
            Some(crate::terminal::TerminalActivity::Failed) => AgentSessionState::Error,
            Some(crate::terminal::TerminalActivity::Idle) => AgentSessionState::Idle,
            Some(crate::terminal::TerminalActivity::Unknown) | None => self.state,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAgentSessionRequest {
    pub runtime: SessionRuntimeSelection,
    pub workspace_root: String,
    pub workspace_mode: WorkspaceMode,
    pub title: Option<String>,
    pub safety: Option<AgentSessionSafety>,
    /// Identifier reserved by the caller so an optimistic view and the
    /// authoritative session share one route. The authority persists and
    /// validates it exactly like a generated identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    /// Queue the initial ACP runtime materialization instead of waiting for the
    /// provider runtime to become ready. Callers that submit a first message
    /// rely on the durable message queue, which waits for the runtime selection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub defer_runtime_materialization: bool,
    /// Built-in tool panels this session should run with.
    ///
    /// The new-session page is the only writer. An absent map follows the
    /// Agent's Config Center switches, which is what every client that does
    /// not offer the choice leaves it as.
    #[serde(default, skip_serializing_if = "SessionToolSettings::is_inherit")]
    pub tools: SessionToolSettings,
    /// Parent main conversation when this session is created as a side chat.
    ///
    /// Side chats belong to their parent conversation: the authority links
    /// them at creation time so they stay addressable by id while never
    /// appearing in top-level session lists across desktop, mobile, or TUI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chat_parent_session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkAgentSessionRequest {
    pub source_session_id: VibexSessionId,
    pub through_sequence: i64,
    pub expected_source_end_sequence: Option<i64>,
}

impl ForkAgentSessionRequest {
    /// [`Self::through_sequence`] value that asks the authority to fork at the
    /// source's current tip, copying the whole committed timeline.
    ///
    /// A session-list action has no timeline position of its own, so it sends
    /// this sentinel instead of inventing one. The authority resolves it to the
    /// source's end sequence in the same read it already performs, which keeps
    /// the cut and the copied range on one snapshot.
    pub const AT_TIP: i64 = i64::MAX;
}

/// Shared session timeline presentation preferences.  The desktop remains the
/// authority for the inherited values; mobile may persist a local override.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTimelineReasoningDisplayMode {
    #[default]
    LatestAtBottom,
    Timeline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTimelineDisplaySettings {
    #[serde(default = "default_show_agent_generation_status")]
    pub show_agent_generation_status: bool,
    #[serde(default)]
    pub reasoning_display_mode: AgentTimelineReasoningDisplayMode,
    #[serde(default)]
    pub reasoning_expanded_by_default: bool,
    #[serde(default)]
    pub enhanced_command_execution_display: bool,
    #[serde(default = "default_enhanced_file_operation_display")]
    pub enhanced_file_operation_display: bool,
    /// Keep runs of tool calls folded into their one-line summary while the
    /// Agent is still working, instead of opening them as work arrives.
    #[serde(default)]
    pub auto_collapse_tool_calls: bool,
}

impl Default for AgentTimelineDisplaySettings {
    fn default() -> Self {
        Self {
            show_agent_generation_status: true,
            reasoning_display_mode: AgentTimelineReasoningDisplayMode::LatestAtBottom,
            reasoning_expanded_by_default: false,
            enhanced_command_execution_display: false,
            enhanced_file_operation_display: true,
            auto_collapse_tool_calls: false,
        }
    }
}

const fn default_show_agent_generation_status() -> bool {
    true
}

const fn default_enhanced_file_operation_display() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameAgentSessionRequest {
    pub session_id: VibexSessionId,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContinueAgentTurnRequest {
    pub session_id: VibexSessionId,
    pub correlation_id: Option<CorrelationId>,
}

/// One goal-control mutation requested by a client.
///
/// The action vocabulary is provider-advertised; callers must have checked
/// [`crate::goal::GoalCapability::supports_control`] before sending. The
/// provider answers with the resulting snapshot when it has one, otherwise the
/// change arrives asynchronously as a `TimelinePayload::Goal` item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentGoalControlRequest {
    pub session_id: VibexSessionId,
    pub action: crate::goal::GoalAction,
    /// Replacement objective for `set`/`edit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective: Option<String>,
    /// Optimistic-concurrency guard: when the live goal revision differs, the
    /// mutation is rejected instead of clobbering a newer goal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    pub correlation_id: Option<CorrelationId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentGoalControlResult {
    /// The snapshot the provider returned inline, when it returned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<crate::goal::GoalSnapshot>,
    /// Timeline items the control appended (control record, snapshot, error).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<crate::timeline::TimelineItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentModelListSource {
    Probed,
    Configured,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelListRequest {
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    pub provider_profile_id: Option<ProviderProfileId>,
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentReasoningEffort {
    pub value: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelCapabilities {
    pub model: String,
    pub default_reasoning_effort: Option<String>,
    #[serde(default)]
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelListResponse {
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    pub provider_kind: ProviderKind,
    pub provider_profile_id: Option<ProviderProfileId>,
    pub models: Vec<String>,
    #[serde(default)]
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
    #[serde(default)]
    pub model_capabilities: Vec<AgentModelCapabilities>,
    pub source: AgentModelListSource,
    pub diagnostics: Vec<ProviderBindingMetadata>,
}

/// Session-level configuration evidence discovered through a stateless
/// provider probe (e.g. an ACP `session/new` handshake). Values are
/// product-safe: raw payloads and native session ids never cross this
/// boundary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionConfigProbe {
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub modes: Vec<ProviderSessionConfigValue>,
    #[serde(default)]
    pub reasoning_efforts: Vec<AgentReasoningEffort>,
    #[serde(default)]
    pub options: Vec<ProviderSessionConfigOption>,
}

impl AgentSessionConfigProbe {
    /// Whether the probed option set has no reasoning dimension at all.
    ///
    /// `reasoning_efforts` is a derived view, so it is empty both for an Agent
    /// with no depth control and for one whose control merely appears only after
    /// a Model switch. Requiring that no advertised option claims the dimension
    /// keeps the second case from being read as the first.
    pub fn options_advertise_no_reasoning_effort(&self) -> bool {
        !self.options.iter().any(|option| {
            let id = option.id.to_ascii_lowercase();
            let category = option
                .category
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            // A `thinking` toggle is a Boolean switch, not a depth scale: it
            // cannot carry `off`/`low`/`high`, so it does not make the Agent a
            // consumer of `reasoning_effort`. Counting it kept Kimi Code looking
            // like a depth-capable Agent and its selection went on carrying a
            // level the Agent has no field for.
            let is_toggle = option.kind == crate::ProviderSessionConfigOptionKind::Boolean;
            let keys = [
                "effort",
                "reasoning_effort",
                "reasoning",
                "thinking_level",
                "thought_level",
            ];
            let named = keys.iter().any(|key| id == *key || category == *key);
            let toggle_named = (id == "thinking" || category == "thinking") && !is_toggle;
            named || toggle_named
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendAgentMessageRequest {
    pub session_id: VibexSessionId,
    pub message_idempotency_key: String,
    pub desired_runtime: SessionRuntimeSelection,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    /// Durable reference metadata. Only the trusted human submission API may
    /// grant read access from explicitly selected tokens; this field alone
    /// never grants access.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<crate::VibexUseMention>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    pub correlation_id: Option<CorrelationId>,
    /// Why this prompt is being sent, recorded on the user timeline item.
    ///
    /// The default keeps every ordinary caller on [`UserMessageDelivery::Prompt`];
    /// only a caller that already interrupted the running turn, such as the
    /// composer queue's resend action, marks the message as a resend.
    #[serde(default, skip_serializing_if = "UserMessageDelivery::is_prompt")]
    pub delivery: UserMessageDelivery,
    /// Authority-composed instructions that open the provider prompt without
    /// becoming the user's message.
    ///
    /// The declared context windows of a delegation and the collaborator routes
    /// of a composer mention both travel here. Neither is shown in the
    /// transcript, used for the session title, or indexed by search, and
    /// neither is an authorization credential: the service behind them
    /// re-authorizes every reference it reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_context: Option<String>,
    /// Who the authority considers the author of this message.
    ///
    /// The authority fills it; no tool argument can set it. A caller that
    /// leaves it alone is a user-facing path, which is why the default is a
    /// person rather than "unknown".
    #[serde(default = "crate::MessageProvenance::human_input")]
    pub provenance: crate::MessageProvenance,
}

/// Rewrites the latest user message of a session and re-runs its turn.
///
/// The authority owns the session timeline, so the desktop timeline editor
/// sends this over the backend facade instead of mutating local state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceUserMessagePayload {
    pub user_sequence: i64,
    pub expected_end_sequence: i64,
    pub message: SendAgentMessageRequest,
}

impl fmt::Debug for SendAgentMessageRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SendAgentMessageRequest")
            .field("session_id", &self.session_id)
            .field(
                "has_message_idempotency_key",
                &!self.message_idempotency_key.is_empty(),
            )
            .field("desired_runtime", &self.desired_runtime)
            .field("has_text", &!self.text.is_empty())
            .field("attachment_count", &self.attachments.len())
            .field("reasoning_effort", &self.reasoning_effort)
            .field("correlation_id", &self.correlation_id)
            .field("delivery", &self.delivery)
            .finish()
    }
}

/// Sends a message into the Agent turn that is already running instead of
/// starting a new turn.
///
/// Only providers that advertise native steering support accept this request;
/// every other provider keeps the unsupported default. Callers must fall back
/// to interrupt + resend when the request is rejected or when the turn ends
/// before the message can be injected.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerAgentMessageRequest {
    pub session_id: VibexSessionId,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    pub correlation_id: Option<CorrelationId>,
    /// Authority-composed instructions that open the steered provider prompt
    /// without becoming the visible timeline message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_context: Option<String>,
    /// Who the authority considers the author of this steered message.
    ///
    /// Defaults to [`crate::MessageProvenance::HumanInput`] for user-facing
    /// callers; delegated callers supply their real provenance explicitly.
    #[serde(default = "crate::MessageProvenance::human_input")]
    pub provenance: crate::MessageProvenance,
}

impl fmt::Debug for SteerAgentMessageRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SteerAgentMessageRequest")
            .field("session_id", &self.session_id)
            .field("has_text", &!self.text.is_empty())
            .field("attachment_count", &self.attachments.len())
            .field("correlation_id", &self.correlation_id)
            .field("has_prompt_context", &self.prompt_context.is_some())
            .field("provenance", &self.provenance)
            .finish()
    }
}

/// How a native steering attempt resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerMessageOutcome {
    /// The message joined the running turn.
    Injected,
    /// The turn ended before injection; the caller must submit an ordinary
    /// message instead.
    PromptRequired,
}

/// Product-safe projection of a native steering attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerAgentMessageResult {
    pub outcome: SteerMessageOutcome,
    /// Timeline items appended for the injected user message. Always empty for
    /// [`SteerMessageOutcome::PromptRequired`].
    #[serde(default)]
    pub items: Vec<TimelineItem>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetMessageSubmissionRequest {
    pub session_id: VibexSessionId,
    pub message_idempotency_key: String,
}

impl fmt::Debug for GetMessageSubmissionRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GetMessageSubmissionRequest")
            .field("session_id", &self.session_id)
            .field(
                "has_message_idempotency_key",
                &!self.message_idempotency_key.is_empty(),
            )
            .finish()
    }
}

/// Product-safe projection of a durable message submission. Payload and
/// provider dispatch internals deliberately stay behind the repository API.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSubmissionState {
    pub submission_id: MessageSubmissionId,
    pub session_id: VibexSessionId,
    pub message_idempotency_key: String,
    pub submission_sequence: i64,
    pub desired_runtime: SessionRuntimeSelection,
    pub required_switch_id: Option<RuntimeSwitchId>,
    pub status: MessageSubmissionStatus,
    pub user_message_timeline_item_id: Option<TimelineItemId>,
    pub error_code: Option<String>,
    pub error_detail_redacted: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub dispatched_at_ms: Option<i64>,
}

impl fmt::Debug for MessageSubmissionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MessageSubmissionState")
            .field("submission_id", &self.submission_id)
            .field("session_id", &self.session_id)
            .field(
                "has_message_idempotency_key",
                &!self.message_idempotency_key.is_empty(),
            )
            .field("submission_sequence", &self.submission_sequence)
            .field("required_switch_id", &self.required_switch_id)
            .field("status", &self.status)
            .field(
                "user_message_timeline_item_id",
                &self.user_message_timeline_item_id,
            )
            .field("error_code", &self.error_code)
            .field("has_error_detail", &self.error_detail_redacted.is_some())
            .field("created_at_ms", &self.created_at_ms)
            .field("updated_at_ms", &self.updated_at_ms)
            .field("dispatched_at_ms", &self.dispatched_at_ms)
            .finish()
    }
}

/// Pre-dispatch message submission projected to UI shells so a session created
/// or messaged from another client renders optimistically while the runtime
/// materializes, without writing a timeline row before dispatch admission.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingMessageSubmission {
    pub submission_id: MessageSubmissionId,
    pub session_id: VibexSessionId,
    pub message_idempotency_key: String,
    pub after_sequence: i64,
    pub submitted_at_ms: i64,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub mentions: Vec<crate::VibexUseMention>,
    #[serde(default)]
    pub provenance: crate::MessageProvenance,
}

impl fmt::Debug for PendingMessageSubmission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingMessageSubmission")
            .field("submission_id", &self.submission_id)
            .field("session_id", &self.session_id)
            .field(
                "has_message_idempotency_key",
                &!self.message_idempotency_key.is_empty(),
            )
            .field("after_sequence", &self.after_sequence)
            .field("submitted_at_ms", &self.submitted_at_ms)
            .field("has_text", &!self.text.is_empty())
            .field("attachment_count", &self.attachments.len())
            .field("mention_count", &self.mentions.len())
            .field("provenance_kind", &self.provenance.kind())
            .finish()
    }
}

/// Live lifecycle notification for a durable message submission.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum MessageSubmissionLiveEvent {
    Queued(PendingMessageSubmission),
    Settled {
        submission_id: MessageSubmissionId,
        session_id: VibexSessionId,
        message_idempotency_key: String,
        status: MessageSubmissionStatus,
    },
}

impl fmt::Debug for MessageSubmissionLiveEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Queued(pending) => formatter.debug_tuple("Queued").field(pending).finish(),
            Self::Settled {
                submission_id,
                session_id,
                message_idempotency_key,
                status,
            } => formatter
                .debug_struct("Settled")
                .field("submission_id", submission_id)
                .field("session_id", session_id)
                .field(
                    "has_message_idempotency_key",
                    &!message_idempotency_key.is_empty(),
                )
                .field("status", status)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchTimelineRequest {
    pub session_id: VibexSessionId,
    /// Return the page that begins just after this sequence.
    pub after_sequence: Option<i64>,
    /// Return the page ending just below this sequence, ordered oldest first.
    /// Mutually exclusive with `after_sequence`, which wins when both are set.
    ///
    /// A backend that predates this cursor ignores the unknown field and
    /// answers with the newest page, so a caller must check that every
    /// returned item sits below `before_sequence` before using the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_sequence: Option<i64>,
    pub limit: u32,
    /// End the window on a conversational turn boundary instead of a raw item
    /// count. When set, `limit` stops bounding the page and the reader returns
    /// at most this many turns, so a page never splits a turn in half.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    /// Upper bound on the payload cost of the returned page.
    ///
    /// `limit` counts items and one item can be a whole file snapshot, so this
    /// bounds what a page actually costs to move. A page always carries at
    /// least one item, so a reader can still make progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
}

/// Reads one item back at full payload depth.
///
/// Pages and live events carry [`crate::TimelinePayloadDepth::Summary`] items,
/// which omit the unbounded tool detail. A reader that opens an activity asks
/// for exactly the item it is about to render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchTimelineItemRequest {
    pub session_id: VibexSessionId,
    /// The sequence of the item to read, as carried by the summary item.
    pub sequence: i64,
    /// Also return the tool's full input, output and diffs, which storage
    /// keeps beside the row (`AgentEventRawExtension::full_detail`).
    ///
    /// Off by default, so a reader that predates the field, or a server that
    /// predates it, keeps getting the row's own bounded text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_full_detail: bool,
}

/// Reads a page of a session's user-turn index.
///
/// A timeline window is bounded, so it cannot answer how many turns a session
/// holds or what the turns above it are about. This is that read: one row per
/// user message, ordered, without any of the payload a window carries. Pages
/// are addressed from the newest end because that is where a reader starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchTurnIndexRequest {
    pub session_id: VibexSessionId,
    /// Return the page ending just below this sequence. `None` reads the
    /// newest page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_sequence: Option<i64>,
    /// How many turns the page may carry.
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvePermissionRequest {
    pub session_id: VibexSessionId,
    pub request_id: RequestId,
    pub resolution: PermissionResolution,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveElicitationRequest {
    pub session_id: VibexSessionId,
    pub request_id: RequestId,
    pub resolution: crate::ElicitationResolution,
}

impl ResolveElicitationRequest {
    pub fn validate(&self) -> crate::VibexResult<()> {
        if self.resolution.request_id != self.request_id
            || self.resolution.session_id != self.session_id
        {
            return Err(crate::VibexError::validation(
                "elicitation_resolution_target_mismatch",
                "elicitation resolution must match the target session and request id",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSummary {
    pub session: AgentSession,
    pub latest_timeline: TimelinePage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapabilitiesResponse {
    pub providers: Vec<ProviderCapabilities>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCommandTrigger {
    Slash,
    Mention,
    Dollar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCommandSourceKind {
    Provider,
    Prompt,
    Skill,
    Reference,
    ClientBuiltin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCommandSelectionBehavior {
    Insert,
    ExecuteImmediately,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCommandExecutionBehavior {
    None,
    ProviderCommand,
    ExpandPromptAndSend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandEntry {
    pub id: String,
    pub trigger: AgentCommandTrigger,
    pub source_kind: AgentCommandSourceKind,
    pub label: String,
    pub description: Option<String>,
    pub insertion_text: String,
    pub command_name: Option<String>,
    pub provider_kind: Option<ProviderKind>,
    pub prompt_id: Option<PromptId>,
    pub skill_id: Option<SkillId>,
    pub reference_path: Option<String>,
    pub selection_behavior: AgentCommandSelectionBehavior,
    pub execution_behavior: AgentCommandExecutionBehavior,
    pub destructive: bool,
    pub metadata: Vec<ProviderBindingMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandDiscoverRequest {
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    pub provider_profile_id: Option<ProviderProfileId>,
    pub session_id: Option<VibexSessionId>,
    pub workspace_id: Option<WorkspaceId>,
    pub trigger: Option<AgentCommandTrigger>,
    pub query: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandDiscoverResponse {
    pub entries: Vec<AgentCommandEntry>,
    pub diagnostics: Vec<ProviderBindingMetadata>,
}

/// One composer discovery result plus the capabilities that decide whether a
/// typed command resolves locally.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandDiscovery {
    pub response: AgentCommandDiscoverResponse,
    pub slash_commands: bool,
    pub skills: bool,
    /// Reusable Prompts offered as `/` quick phrases, most used first.
    ///
    /// They travel beside `response.entries` because the composer shows the two
    /// lists in separate tabs of one popup: fetching them together keeps tab
    /// switching local instead of a round trip through the authority.
    #[serde(default)]
    pub quick_phrases: Vec<AgentCommandEntry>,
    /// The collaborators and direct delegation actions the `@` popup offers on
    /// its second tab.
    ///
    /// They travel beside the workspace file references in `response.entries`
    /// for the same reason as the quick phrases: one discovery answers both
    /// tabs, so switching between the files and the delegation list never
    /// returns to the authority.
    #[serde(default)]
    pub delegation_entries: Vec<AgentCommandEntry>,
    /// The conversations the `@` popup offers on its third tab.
    ///
    /// A conversation is context a task may point at, not a delegation target,
    /// so it travels apart from the collaborators: the popup draws it under
    /// its own heading instead of mixing two different actions in one list.
    #[serde(default)]
    pub session_entries: Vec<AgentCommandEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandExecuteRequest {
    pub session_id: VibexSessionId,
    pub command_id: Option<String>,
    pub trigger: AgentCommandTrigger,
    pub source_kind: AgentCommandSourceKind,
    pub command_text: String,
    pub command_name: Option<String>,
    pub arguments: Option<String>,
    pub prompt_id: Option<PromptId>,
    #[serde(default)]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    pub correlation_id: Option<CorrelationId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCommandExecuteStatus {
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandExecuteResult {
    pub status: AgentCommandExecuteStatus,
    pub message: Option<String>,
    pub items: Vec<TimelineItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeline_item_read_asks_for_full_detail_only_when_told_to() {
        let session_id = VibexSessionId::new();
        let legacy: FetchTimelineItemRequest = serde_json::from_value(serde_json::json!({
            "sessionId": session_id.as_str(),
            "sequence": 4
        }))
        .unwrap();
        assert!(!legacy.include_full_detail);
        let plain = serde_json::to_value(&legacy).unwrap();
        assert!(plain.get("includeFullDetail").is_none());
        let full = FetchTimelineItemRequest {
            include_full_detail: true,
            ..legacy
        };
        assert_eq!(
            serde_json::to_value(&full).unwrap()["includeFullDetail"],
            serde_json::json!(true)
        );
    }

    #[test]
    fn session_tool_settings_inherit_follows_the_agent_and_overrides_win() {
        let mut defaults = AgentToolPreferences::default();
        defaults.set_enabled("claude", AgentBuiltinTool::Computer, false);
        let mut session = SessionToolSettings::default();
        assert!(session.is_inherit());
        assert_eq!(
            session.resolve(&defaults, "claude"),
            [AgentBuiltinTool::Browser, AgentBuiltinTool::Phone]
                .into_iter()
                .collect()
        );

        // An explicit "on" beats a disabled Agent default, and an explicit
        // "off" beats an enabled one. Neither is written back to the Agent.
        session.set(AgentBuiltinTool::Computer, SessionToolChoice::On);
        session.set(AgentBuiltinTool::Browser, SessionToolChoice::Off);
        assert!(!session.is_inherit());
        assert_eq!(
            session.resolve(&defaults, "claude"),
            [AgentBuiltinTool::Computer, AgentBuiltinTool::Phone]
                .into_iter()
                .collect()
        );
        assert!(!defaults.enabled("claude", AgentBuiltinTool::Computer));

        // Recording "inherit" removes the entry rather than storing a third
        // value, so a reset is byte-identical to an untouched session.
        session.set(AgentBuiltinTool::Browser, SessionToolChoice::Inherit);
        session.set(AgentBuiltinTool::Computer, SessionToolChoice::Inherit);
        assert!(session.is_inherit());
        assert_eq!(session.choices, BTreeMap::new());
        assert_eq!(
            session.resolve(&defaults, "claude"),
            [AgentBuiltinTool::Browser, AgentBuiltinTool::Phone]
                .into_iter()
                .collect()
        );
    }

    #[test]
    fn session_tool_settings_round_trip_and_ignore_unknown_panels() {
        let mut session = SessionToolSettings::default();
        session.set(AgentBuiltinTool::Browser, SessionToolChoice::Off);
        assert_eq!(
            serde_json::to_value(&session).unwrap(),
            serde_json::json!({ "choices": { "browser": "off" } })
        );
        let decoded: SessionToolSettings =
            serde_json::from_value(serde_json::json!({ "choices": { "browser": "off" } })).unwrap();
        assert_eq!(decoded, session);
        assert_eq!(SessionToolSettings::default().choices, BTreeMap::new());
        // A session written before this field existed decodes as "follow the
        // Agent", never as "everything off".
        let legacy: SessionToolSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(legacy.is_inherit());

        let mut hand_edited: SessionToolSettings = serde_json::from_value(serde_json::json!({
            "choices": { "browser": "on", "terminal": "off" },
        }))
        .unwrap();
        hand_edited.normalize();
        assert_eq!(hand_edited.choices.len(), 1);
        assert_eq!(
            hand_edited.choice(AgentBuiltinTool::Browser),
            SessionToolChoice::On
        );
    }

    #[test]
    fn builtin_tool_preferences_default_on_and_record_only_deviations() {
        let mut preferences = AgentToolPreferences::default();
        // A fresh install carries empty sets: every Agent starts from the
        // documented default, including one that appears after this was saved.
        assert!(preferences.enabled("claude", AgentBuiltinTool::Browser));
        assert!(preferences.enabled("claude", AgentBuiltinTool::Computer));
        assert!(preferences.enabled("claude", AgentBuiltinTool::Phone));
        assert_eq!(
            serde_json::to_value(&preferences).unwrap(),
            serde_json::json!({})
        );
        assert_eq!(
            AgentBuiltinTool::ALL.map(AgentBuiltinTool::as_str),
            ["browser", "computer", "phone"]
        );

        preferences.set_enabled("claude", AgentBuiltinTool::Browser, false);
        assert!(!preferences.enabled("claude", AgentBuiltinTool::Browser));
        assert!(preferences.enabled("claude", AgentBuiltinTool::Computer));

        let json = serde_json::to_value(&preferences).unwrap();
        assert_eq!(json["browserDisabled"], serde_json::json!(["claude"]));
        assert!(json.get("computerDisabled").is_none());
        let decoded: AgentToolPreferences = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, preferences);

        // Turning it back on removes the deviation rather than storing a
        // second, contradictory answer.
        preferences.set_enabled("claude", AgentBuiltinTool::Browser, true);
        assert!(preferences.browser_disabled().is_empty());
        // An id that cannot be an Agent id is refused instead of stored.
        preferences.set_enabled("  ", AgentBuiltinTool::Computer, false);
        preferences.set_enabled(
            &"x".repeat(MAX_AGENT_ID_CHARS + 1),
            AgentBuiltinTool::Computer,
            false,
        );
        assert!(preferences.computer_disabled().is_empty());
    }

    #[test]
    fn builtin_tool_preference_normalization_drops_unusable_hand_edits() {
        let mut decoded: AgentToolPreferences = serde_json::from_value(serde_json::json!({
            "browserDisabled": ["claude", "", "   ", "x".repeat(MAX_AGENT_ID_CHARS + 1)],
            "computerDisabled": ["codex"],
        }))
        .unwrap();
        decoded.normalize();
        assert_eq!(
            decoded
                .browser_disabled()
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["claude".to_string()]
        );
        assert_eq!(
            decoded
                .computer_disabled()
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["codex".to_string()]
        );
    }

    #[test]
    fn session_title_normalization_collapses_whitespace_and_bounds_unicode() {
        assert_eq!(
            normalize_agent_session_title("  plan\n\t the release  "),
            Some("plan the release".to_string())
        );
        assert_eq!(normalize_agent_session_title(" \n\t "), None);

        let title = normalize_agent_session_title(&"你".repeat(121)).unwrap();
        assert_eq!(title.chars().count(), MAX_AGENT_SESSION_TITLE_CHARS);
    }

    #[test]
    fn continuation_requirement_uses_turn_completion_for_idle_and_error_sessions() {
        assert!(agent_session_turn_requires_continuation(
            AgentSessionState::Idle,
            Some(false)
        ));
        assert!(!agent_session_turn_requires_continuation(
            AgentSessionState::Idle,
            Some(true)
        ));
        assert!(!agent_session_turn_requires_continuation(
            AgentSessionState::Idle,
            None
        ));
        assert!(agent_session_turn_requires_continuation(
            AgentSessionState::Error,
            Some(false)
        ));
        assert!(agent_session_turn_requires_continuation(
            AgentSessionState::Error,
            None
        ));
        assert!(!agent_session_turn_requires_continuation(
            AgentSessionState::Error,
            Some(true)
        ));
        assert!(!agent_session_turn_requires_continuation(
            AgentSessionState::NeedsInput,
            Some(false)
        ));
        assert!(!agent_session_turn_requires_continuation(
            AgentSessionState::Running,
            Some(false)
        ));
    }

    #[test]
    fn durable_send_request_serializes_required_runtime_and_idempotency_key() {
        let request = SendAgentMessageRequest {
            mentions: Vec::new(),
            session_id: VibexSessionId::new(),
            message_idempotency_key: "message-1".to_string(),
            desired_runtime: SessionRuntimeSelection {
                reasoning_effort: Some("high".to_string()),
                ..SessionRuntimeSelection::provider(
                    AgentId::parse("codex").unwrap(),
                    ProviderProfileId::parse("provider_openai").unwrap(),
                    "gpt-5",
                )
            },
            text: "prompt-secret-SHOULD-NOT-DEBUG".to_string(),
            attachments: vec![MessageAttachment {
                label: "secret-attachment".to_string(),
                mime_type: Some("text/plain".to_string()),
                uri: Some("file:///private/secret.txt".to_string()),
                inline_text_offset: None,
            }],
            reasoning_effort: Some("high".to_string()),
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: crate::MessageProvenance::HumanInput,
        };

        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(json["messageIdempotencyKey"], "message-1");
        assert_eq!(json["desiredRuntime"]["agentId"], "codex");
        assert_eq!(json["desiredRuntime"]["modelId"], "gpt-5");
        let debug = format!("{request:?}");
        assert!(!debug.contains("prompt-secret-SHOULD-NOT-DEBUG"));
        assert!(!debug.contains("secret-attachment"));
        assert!(!debug.contains("/private/secret.txt"));
        assert!(!debug.contains("message-1"));

        let query = GetMessageSubmissionRequest {
            session_id: request.session_id.clone(),
            message_idempotency_key: "message-query-secret".to_string(),
        };
        assert!(!format!("{query:?}").contains("message-query-secret"));

        let state = MessageSubmissionState {
            submission_id: MessageSubmissionId::new(),
            session_id: request.session_id,
            message_idempotency_key: "message-state-secret".to_string(),
            submission_sequence: 1,
            desired_runtime: request.desired_runtime,
            required_switch_id: None,
            status: MessageSubmissionStatus::Completed,
            user_message_timeline_item_id: None,
            error_code: None,
            error_detail_redacted: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            dispatched_at_ms: Some(2),
        };
        assert!(!format!("{state:?}").contains("message-state-secret"));
    }

    #[test]
    fn notification_intents_have_stable_ids_bounded_ttl_and_no_message_content() {
        let session_id = VibexSessionId::new();
        let source_event_id = TimelineItemId::new();
        let payload = crate::TimelinePayload::AgentMessage(crate::AgentMessagePayload {
            text: "private answer that must not enter a notification".to_string(),
            is_final: true,
        });
        let item = TimelineItem {
            id: source_event_id.clone(),
            session_id: session_id.clone(),
            sequence: 7,
            timestamp_ms: 1_000,
            source: crate::TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: crate::TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: crate::TimelinePayloadDepth::Detail,
            payload,
        };
        let request_id = RequestId::new();

        let approval = AgentNotificationIntent::approval_required(&item, request_id.clone());
        assert_eq!(
            approval.notification_id,
            format!("approval.{}.{}", session_id.as_str(), request_id.as_str())
        );
        assert_eq!(approval.source_event_id, source_event_id);
        assert_eq!(approval.opaque_locator, session_id.as_str());
        assert_eq!(
            approval.expires_at_ms - approval.created_at_ms,
            AGENT_ATTENTION_NOTIFICATION_TTL_MS
        );
        assert_eq!(
            approval,
            AgentNotificationIntent::approval_required(&item, request_id.clone())
        );
        let approval_json = serde_json::to_value(&approval).unwrap();
        assert_eq!(approval_json["kind"]["type"], "approval_required");
        assert_eq!(
            approval_json["kind"]["data"]["requestId"],
            request_id.as_str()
        );
        assert!(approval_json["kind"]["data"].get("request_id").is_none());

        let completed = AgentNotificationIntent::turn_completed(&item);
        assert_eq!(
            completed.expires_at_ms - completed.created_at_ms,
            AGENT_TERMINAL_NOTIFICATION_TTL_MS
        );
        let encoded = serde_json::to_string(&completed).unwrap();
        assert!(!encoded.contains("private answer"));
        assert!(!format!("{completed:?}").contains("private answer"));
    }

    #[test]
    fn fetch_timeline_before_cursor_is_optional_but_stable_once_used() {
        let session_id = VibexSessionId::new();
        let without = FetchTimelineRequest {
            session_id: session_id.clone(),
            after_sequence: None,
            before_sequence: None,
            limit: 50,
            max_turns: None,
            max_bytes: None,
        };
        let json = serde_json::to_value(&without).unwrap();
        // An absent cursor stays off the wire so older relays never see it.
        assert!(json.get("beforeSequence").is_none());
        // An old payload without the field still decodes.
        let decoded: FetchTimelineRequest = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, without);

        let with = FetchTimelineRequest {
            before_sequence: Some(42),
            ..without
        };
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["beforeSequence"], 42);
        let decoded: FetchTimelineRequest = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, with);
    }
}
