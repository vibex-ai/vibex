//! Shared contracts for third-party hosted Cloud Assistants inside Vibex Bot Space.
//!
//! Cloud Assistants (`BotBackingKind::CloudAssistant`) are strictly orthogonal to
//! local ACP coding Agents: they never receive local workspace paths, Git repos,
//! terminals, local MCP servers, or Model Provider credentials.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::{VibexError, VibexResult};
use crate::ids::{BotId, BotItemId, BotWaitId, CloudAssistantAccountId, VibexSessionId};

/// Built-in connector ID for Manus Open API v2.
pub const CLOUD_ASSISTANT_CONNECTOR_MANUS: &str = "builtin:manus";

/// Canonical placeholder ID for an account's primary conversation.
pub const CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID: &str = "main";

/// Default multi-day TTL for cross-Bot cloud handoffs (72 hours).
pub const CLOUD_ASSISTANT_DEFAULT_HANDOFF_TTL_MS: i64 = 72 * 60 * 60 * 1000;

/// Retention window for outbound pending echo matching (24 hours).
pub const CLOUD_ASSISTANT_PENDING_ECHO_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// Maximum bounded summary bytes returned from a settled cloud handoff.
pub const CLOUD_ASSISTANT_MAX_HANDOFF_RESULT_BYTES: usize = 8 * 1024;

/// Maximum outbound prompt bytes for a cross-Bot cloud handoff.
pub const CLOUD_ASSISTANT_MAX_HANDOFF_PROMPT_BYTES: usize = 16 * 1024;

/// Maximum outbound context summary bytes for a cross-Bot cloud handoff.
pub const CLOUD_ASSISTANT_MAX_HANDOFF_SUMMARY_BYTES: usize = 8 * 1024;

/// Maximum attachment download / upload size (20 MiB).
pub const CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// Maximum attachment size inlined directly into timeline previews (12 MiB).
pub const CLOUD_ASSISTANT_MAX_INLINE_ATTACHMENT_BYTES: usize = 12 * 1024 * 1024;

/// Maximum retained deduplication rows per mirrored conversation.
pub const CLOUD_ASSISTANT_SEEN_RETENTION_LIMIT: usize = 1_000;

/// Prefix placed on `TimelineItem.provider_correlation_id` for mirrored Cloud
/// Assistant messages so all clients can render `Via <Service>` and
/// `Proactive update` origin pills without changing `TimelineItem` schema.
pub const CLOUD_ASSISTANT_MSG_CORRELATION_PREFIX: &str = "cloud_msg:";

/// Encodes message origin provenance and remote ID into a `provider_correlation_id`.
pub fn encode_cloud_message_correlation(
    origin: CloudAssistantMessageOrigin,
    connector_label: &str,
    remote_message_id: &str,
) -> String {
    let tag = match origin {
        CloudAssistantMessageOrigin::VibexUser => "vibex_user",
        CloudAssistantMessageOrigin::VibexHandoff => "vibex_handoff",
        CloudAssistantMessageOrigin::ExternalApp => "external_app",
        CloudAssistantMessageOrigin::CloudAssistant => "cloud_assistant",
        CloudAssistantMessageOrigin::CloudProactive => "cloud_proactive",
    };
    let clean_label = connector_label.replace(':', " ");
    format!("{CLOUD_ASSISTANT_MSG_CORRELATION_PREFIX}{tag}:{clean_label}:{remote_message_id}")
}

/// Parses a Cloud Assistant message correlation ID back into its origin and service label.
pub fn decode_cloud_message_origin(
    provider_correlation_id: &str,
) -> Option<(CloudAssistantMessageOrigin, Option<String>)> {
    let rest = provider_correlation_id.strip_prefix(CLOUD_ASSISTANT_MSG_CORRELATION_PREFIX)?;
    let mut parts = rest.splitn(3, ':');
    let tag = parts.next()?;
    let label = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let origin = match tag {
        "vibex_user" => CloudAssistantMessageOrigin::VibexUser,
        "vibex_handoff" => CloudAssistantMessageOrigin::VibexHandoff,
        "external_app" => CloudAssistantMessageOrigin::ExternalApp,
        "cloud_assistant" => CloudAssistantMessageOrigin::CloudAssistant,
        "cloud_proactive" => CloudAssistantMessageOrigin::CloudProactive,
        _ => return None,
    };
    Some((origin, label))
}

/// Stable connector identifier:
/// - Built-in official connectors: `builtin:<slug>` (e.g. `builtin:manus`)
/// - Plugin-contributed connectors: `plugin:<plugin_id>:<connector_slug>`
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CloudAssistantConnectorId(String);

impl CloudAssistantConnectorId {
    pub fn parse(value: impl Into<String>) -> VibexResult<Self> {
        let value = value.into();
        if is_valid_connector_id(&value) {
            Ok(Self(value))
        } else {
            Err(VibexError::validation(
                "invalid_cloud_assistant_connector_id",
                "cloud assistant connector id must be `builtin:<slug>` or `plugin:<plugin_id>:<slug>`",
            )
            .with_diagnostic("connectorId", value))
        }
    }

    pub fn builtin_manus() -> Self {
        Self(CLOUD_ASSISTANT_CONNECTOR_MANUS.to_string())
    }

    pub fn plugin(plugin_id: &str, slug: &str) -> VibexResult<Self> {
        Self::parse(format!("plugin:{plugin_id}:{slug}"))
    }

    pub fn is_builtin(&self) -> bool {
        self.0.starts_with("builtin:")
    }

    /// Returns `(plugin_id, connector_slug)` when this connector is plugin-contributed.
    pub fn plugin_parts(&self) -> Option<(&str, &str)> {
        let rest = self.0.strip_prefix("plugin:")?;
        rest.split_once(':')
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for CloudAssistantConnectorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CloudAssistantConnectorId {
    type Err = VibexError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for CloudAssistantConnectorId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CloudAssistantConnectorId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(serde::de::Error::custom)
    }
}

fn is_slug_segment(seg: &str, max_len: usize) -> bool {
    !seg.is_empty()
        && seg.len() <= max_len
        && !seg.starts_with('-')
        && !seg.ends_with('-')
        && seg
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_valid_connector_id(value: &str) -> bool {
    if let Some(slug) = value.strip_prefix("builtin:") {
        return is_slug_segment(slug, 48);
    }
    if let Some(rest) = value.strip_prefix("plugin:") {
        let mut parts = rest.split(':');
        let Some(plugin_id) = parts.next() else {
            return false;
        };
        let Some(slug) = parts.next() else {
            return false;
        };
        if parts.next().is_some() {
            return false;
        }
        return !plugin_id.is_empty()
            && plugin_id.len() <= 96
            && plugin_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
            && is_slug_segment(slug, 48);
    }
    false
}

/// Live reachability and health state of a connected Cloud Assistant account.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantConnectionState {
    #[default]
    Ready,
    SignedOut,
    Unreachable,
    Paused,
    DisabledByAdvisory,
}

impl CloudAssistantConnectionState {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::SignedOut => "signed_out",
            Self::Unreachable => "unreachable",
            Self::Paused => "paused",
            Self::DisabledByAdvisory => "disabled_by_advisory",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value.trim() {
            "signed_out" => Self::SignedOut,
            "unreachable" => Self::Unreachable,
            "paused" => Self::Paused,
            "disabled_by_advisory" => Self::DisabledByAdvisory,
            _ => Self::Ready,
        }
    }

    pub const fn accepts_dispatch(self) -> bool {
        matches!(self, Self::Ready)
    }
}

/// Authentication mechanism used by a Cloud Assistant connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantAuthKind {
    ApiKey,
    OAuthPkce,
    OAuthDevice,
    PluginGuided,
}

/// Static capability profile advertised by a Cloud Assistant connector.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantCapabilities {
    pub list_conversations: bool,
    pub create_conversation: bool,
    pub image_input: bool,
    pub attachment_download: bool,
    pub approvals: bool,
    pub cancel_turn: bool,
    pub subtasks: bool,
    pub asleep_check: bool,
    pub live_status_stream: bool,
}

/// Polling cadence parameters owned by each connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantPollProfile {
    pub turn_poll_ms: u64,
    pub idle_poll_ms: u64,
    pub long_turn_threshold_ms: u64,
}

impl Default for CloudAssistantPollProfile {
    fn default() -> Self {
        Self {
            turn_poll_ms: 2_000,
            idle_poll_ms: 45_000,
            long_turn_threshold_ms: 180_000,
        }
    }
}

/// Metadata describing an available Cloud Assistant connector for Connect UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantConnectorSummary {
    pub connector_id: CloudAssistantConnectorId,
    pub display_name: String,
    pub description: String,
    /// Localized connector descriptions keyed by BCP-47 locale tag
    /// (inherited from the owning plugin manifest when available).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub description_locales: BTreeMap<String, String>,
    pub auth_kind: CloudAssistantAuthKind,
    pub capabilities: CloudAssistantCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_help_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_home_url: Option<String>,
    pub is_builtin: bool,
    /// Owning plugin ID when `is_builtin == false` (e.g. `acme.research-cloud`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// Allowlisted outbound HTTPS host rules declared by the owning plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    /// Whether the plugin's OAuth connection is currently active (for OAuth connectors).
    #[serde(default)]
    pub oauth_connected: bool,
    /// Optional default plugin logo encoded as a `data:` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_data_uri: Option<String>,
    /// Optional light-theme plugin logo encoded as a `data:` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_light_data_uri: Option<String>,
    /// Optional dark-theme plugin logo encoded as a `data:` URI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_dark_data_uri: Option<String>,
}

impl CloudAssistantConnectorSummary {
    /// Resolves the best plugin logo data URI for the active light/dark theme.
    pub fn icon_for_theme(&self, dark_mode: bool) -> Option<&str> {
        crate::resolve_themed_icon_path(
            self.icon_data_uri.as_deref(),
            self.icon_light_data_uri.as_deref(),
            self.icon_dark_data_uri.as_deref(),
            dark_mode,
        )
    }
}

/// Origin provenance of a message mirrored in a Cloud Assistant conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantMessageOrigin {
    VibexUser,
    VibexHandoff,
    ExternalApp,
    CloudAssistant,
    CloudProactive,
}

/// Lifecycle state of an asynchronous subtask reported by a Cloud Assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantSubtaskStatus {
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantSubtaskStep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantSubtask {
    pub title: String,
    pub status: CloudAssistantSubtaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
    #[serde(default)]
    pub steps: Vec<CloudAssistantSubtaskStep>,
}

/// Semantic kind of an actionable approval option raised by a Cloud Assistant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantApprovalOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

impl CloudAssistantApprovalOptionKind {
    pub const fn is_single_use(self) -> bool {
        matches!(self, Self::AllowOnce | Self::RejectOnce)
    }

    pub const fn is_allow(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantApprovalOption {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub kind: CloudAssistantApprovalOptionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantApprovalTicketStatus {
    Pending,
    Approved,
    Denied,
    AnsweredElsewhere,
    Canceled,
}

impl CloudAssistantApprovalTicketStatus {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::AnsweredElsewhere => "answered_elsewhere",
            Self::Canceled => "canceled",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value.trim() {
            "approved" => Self::Approved,
            "denied" => Self::Denied,
            "answered_elsewhere" => Self::AnsweredElsewhere,
            "canceled" => Self::Canceled,
            _ => Self::Pending,
        }
    }

    pub const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

/// Durable approval ticket bubbled from a Cloud Assistant into `Needs you`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantApprovalTicket {
    pub ticket_id: String,
    pub account_id: CloudAssistantAccountId,
    pub remote_conversation_id: String,
    pub remote_ask_id: String,
    #[serde(default)]
    pub remote_ask_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_item_id: Option<BotItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub options: Vec<CloudAssistantApprovalOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_url: Option<String>,
    #[serde(default)]
    pub once_only: bool,
    pub status: CloudAssistantApprovalTicketStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Lifecycle phase of a local Bot -> Cloud Assistant handoff ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantHandoffPhase {
    AwaitingConsent,
    Dispatching,
    Running,
    AwaitingApproval,
    Completed,
    Declined,
    Canceled,
    Expired,
    Failed,
}

impl CloudAssistantHandoffPhase {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::AwaitingConsent => "awaiting_consent",
            Self::Dispatching => "dispatching",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Completed => "completed",
            Self::Declined => "declined",
            Self::Canceled => "canceled",
            Self::Expired => "expired",
            Self::Failed => "failed",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value.trim() {
            "awaiting_consent" => Self::AwaitingConsent,
            "dispatching" => Self::Dispatching,
            "running" => Self::Running,
            "awaiting_approval" => Self::AwaitingApproval,
            "completed" => Self::Completed,
            "declined" => Self::Declined,
            "canceled" => Self::Canceled,
            "expired" => Self::Expired,
            _ => Self::Failed,
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Declined | Self::Canceled | Self::Expired | Self::Failed
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantHandoffOrigin {
    #[default]
    OwnerDirect,
    BotAutonomous,
    RoutineRun,
    RoomTurn,
}

impl CloudAssistantHandoffOrigin {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::OwnerDirect => "owner_direct",
            Self::BotAutonomous => "bot_autonomous",
            Self::RoutineRun => "routine_run",
            Self::RoomTurn => "room_turn",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value.trim() {
            "bot_autonomous" => Self::BotAutonomous,
            "routine_run" => Self::RoutineRun,
            "room_turn" => Self::RoomTurn,
            _ => Self::OwnerDirect,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantHandoffConversationMode {
    #[default]
    Primary,
    NewIfSupported,
}

/// Durable record of one cross-Bot handoff from a local Bot/session to a Cloud Assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantHandoffRecord {
    pub handoff_id: String,
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bot_id: Option<BotId>,
    pub source_session_id: VibexSessionId,
    /// When set, this handoff originated in a `BotRoom` group chat and its
    /// settled reply / terminal status MUST be delivered back into that room
    /// instead of waking a local Bot's private home DM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_room_id: Option<String>,
    pub source_origin: CloudAssistantHandoffOrigin,
    pub target_account_id: CloudAssistantAccountId,
    pub target_bot_id: BotId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_conversation_id: Option<String>,
    pub title: String,
    pub outbound_prompt: String,
    #[serde(default)]
    pub outbound_summary: String,
    #[serde(default)]
    pub redaction_warning: bool,
    pub phase: CloudAssistantHandoffPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_wait_id: Option<BotWaitId>,
    pub expires_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redeemed_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Per-(source_bot, target_cloud_account) outbound consent grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantHandoffGrant {
    pub source_bot_id: BotId,
    pub target_account_id: CloudAssistantAccountId,
    #[serde(default)]
    pub auto_approve_handoff: bool,
    #[serde(default)]
    pub allow_in_routines: bool,
    #[serde(default = "default_max_routine_runs_day")]
    pub max_routine_runs_day: u32,
    pub granted_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_max_routine_runs_day() -> u32 {
    5
}

/// Persisted Cloud Assistant account row (never carries raw secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantAccountRecord {
    pub account_id: CloudAssistantAccountId,
    pub connector_id: CloudAssistantConnectorId,
    pub bot_id: BotId,
    pub remote_account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
    pub connection_state: CloudAssistantConnectionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_detail: Option<String>,
    pub receive_proactive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at_ms: Option<i64>,
    #[serde(default)]
    pub connector_meta_json: String,
    /// Owning plugin ID for plugin-contributed connectors (migration v116).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// Installed plugin version bound to this account at connect/upgrade time (migration v116).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// UI-ready view of a connected Cloud Assistant account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantAccountView {
    pub account_id: CloudAssistantAccountId,
    pub connector_id: CloudAssistantConnectorId,
    pub connector_display_name: String,
    pub bot_id: BotId,
    pub remote_account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    pub connection_state: CloudAssistantConnectionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_detail: Option<String>,
    pub receive_proactive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at_ms: Option<i64>,
    pub capabilities: CloudAssistantCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_home_url: Option<String>,
    #[serde(default)]
    pub active_handoff_count: u32,
    #[serde(default)]
    pub pending_approval_count: u32,
    /// Owning plugin ID for plugin-contributed connectors (Phase 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    /// Installed plugin version last observed for this account (Phase 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Persisted mapping between a remote cloud conversation and a local `CloudMirror` session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantConversationRecord {
    pub account_id: CloudAssistantAccountId,
    pub remote_conversation_id: String,
    pub session_id: VibexSessionId,
    pub title: String,
    pub is_primary: bool,
    pub initial_imported: bool,
    pub asking_in_flight: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_handoff_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_cursor: Option<String>,
    pub last_used_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_polled_at_ms: Option<i64>,
    pub archived: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// UI-ready remote conversation entry returned by `list_cloud_assistant_conversations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantConversationView {
    pub account_id: CloudAssistantAccountId,
    pub remote_conversation_id: String,
    pub title: String,
    pub is_primary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
}

/// Discrimination for Cloud Assistant decision cards in `Needs you`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantNeedsYouKind {
    ApproveHandoffSend,
    ApproveCloudAction,
    ExternalAppRequired,
}

/// Structured Cloud Assistant payload embedded on `BotNeedsYouEntry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantNeedsYouPayload {
    pub kind: CloudAssistantNeedsYouKind,
    pub account_id: CloudAssistantAccountId,
    pub connector_display_name: String,
    pub cloud_bot_id: BotId,
    pub cloud_bot_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_bot_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbound_draft: Option<String>,
    #[serde(default)]
    pub redaction_warning: bool,
    #[serde(default)]
    pub once_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approval_options: Vec<CloudAssistantApprovalOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_url: Option<String>,
}

/// Structured detail payload for `BotTimelineEventKind::CloudAssistantHandoffCard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantHandoffCardPayload {
    pub handoff_id: String,
    pub target_account_id: CloudAssistantAccountId,
    pub target_bot_id: BotId,
    pub target_bot_name: String,
    pub connector_display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_session_id: Option<VibexSessionId>,
    pub phase: CloudAssistantHandoffPhase,
    pub title: String,
    pub outbound_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_message: Option<String>,
    #[serde(default)]
    pub redaction_warning: bool,
    pub updated_at_ms: i64,
}

/// Request to connect a new Cloud Assistant account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantConnectRequest {
    pub connector_id: CloudAssistantConnectorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    /// Optional 3D Bot silhouette selected or customized in the Connect dialog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_silhouette: Option<crate::BotSilhouetteSpec>,
}

/// Result of connecting a Cloud Assistant account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantConnectResult {
    pub account: CloudAssistantAccountView,
    pub bot: crate::BotRecord,
    /// True when the remote account was already connected and its credentials were refreshed.
    #[serde(default)]
    pub duplicate_reconnected: bool,
}

/// Request to refresh credentials for an existing Cloud Assistant account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantReconnectRequest {
    pub account_id: CloudAssistantAccountId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
}

/// Mutable user-owned preferences for a connected Cloud Assistant account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantAccountUpdateRequest {
    pub account_id: CloudAssistantAccountId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receive_proactive: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
}

/// Request to open an existing remote conversation (or create a new one when supported).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantOpenConversationRequest {
    pub account_id: CloudAssistantAccountId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_conversation_id: Option<String>,
    /// Optional local mirror session ID to open/sync directly (used by sidebar topic clicks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// When `true`, opening an archived conversation lazily imports/refreshes its
    /// history for read-only viewing without unarchiving it.
    #[serde(default)]
    pub preserve_archived: bool,
}

/// Result of opening a remote conversation in Vibex.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantOpenConversationResult {
    pub conversation: CloudAssistantConversationView,
    pub session: crate::AgentSession,
}

/// Request to answer a pending Cloud Assistant approval ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantResolveApprovalRequest {
    pub ticket_id: String,
    pub option_id: String,
}

/// Owner decision on an `AwaitingConsent` outbound cloud handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAssistantHandoffConsentDecision {
    SendOnce,
    SendAndAlwaysAllow,
    Decline,
}

/// Request to confirm, edit-and-send, or decline an outbound handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantResolveHandoffConsentRequest {
    pub handoff_id: String,
    pub decision: CloudAssistantHandoffConsentDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_prompt: Option<String>,
}

/// Request to update or revoke a per-(local_bot, cloud_account) handoff grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAssistantHandoffGrantRequest {
    pub source_bot_id: BotId,
    pub target_account_id: CloudAssistantAccountId,
    pub auto_approve_handoff: bool,
    #[serde(default)]
    pub allow_in_routines: bool,
    #[serde(default = "default_max_routine_runs_day")]
    pub max_routine_runs_day: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connector_id_validation_accepts_builtin_and_plugin_forms() {
        assert_eq!(
            CloudAssistantConnectorId::parse("builtin:manus")
                .unwrap()
                .as_str(),
            "builtin:manus"
        );
        assert!(
            CloudAssistantConnectorId::parse("plugin:acme.cloud:researcher")
                .unwrap()
                .as_str()
                == "plugin:acme.cloud:researcher"
        );
        for invalid in [
            "",
            "manus",
            "builtin:",
            "builtin:Manus",
            "builtin:-bad",
            "plugin:onlyone",
            "plugin:a:b:c",
        ] {
            assert!(
                CloudAssistantConnectorId::parse(invalid).is_err(),
                "expected invalid connector id: {invalid}"
            );
        }
    }

    #[test]
    fn handoff_phase_and_connection_state_roundtrip() {
        for state in [
            CloudAssistantConnectionState::Ready,
            CloudAssistantConnectionState::SignedOut,
            CloudAssistantConnectionState::Unreachable,
            CloudAssistantConnectionState::Paused,
            CloudAssistantConnectionState::DisabledByAdvisory,
        ] {
            assert_eq!(
                CloudAssistantConnectionState::from_db_str(state.as_db_str()),
                state
            );
        }
        for phase in [
            CloudAssistantHandoffPhase::AwaitingConsent,
            CloudAssistantHandoffPhase::Dispatching,
            CloudAssistantHandoffPhase::Running,
            CloudAssistantHandoffPhase::AwaitingApproval,
            CloudAssistantHandoffPhase::Completed,
            CloudAssistantHandoffPhase::Declined,
            CloudAssistantHandoffPhase::Canceled,
            CloudAssistantHandoffPhase::Expired,
            CloudAssistantHandoffPhase::Failed,
        ] {
            assert_eq!(
                CloudAssistantHandoffPhase::from_db_str(phase.as_db_str()),
                phase
            );
        }
    }
}
