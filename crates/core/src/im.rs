//! Contracts for IM chat channels.
//!
//! An IM channel connects an external messaging account (Telegram, Lark) to one
//! local Vibex runtime. The runtime owns the channel, its external identities,
//! and the session bindings; the contracts here are the platform-neutral shape
//! that the runtime, the backend facade, and the desktop settings page share.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::agent_config::AgentId;
use crate::ids::{ImBindingId, ImChannelId, ImPrincipalId, VibexSessionId};
use crate::runtime::{RuntimeAuthSource, RuntimeModelSelection, SessionRuntimeSelection};
use crate::workspace::WorkspaceMode;

/// The IM platforms Vibex can host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImChannelKind {
    Telegram,
    Lark,
    /// Connector plugin implementing an external chat platform (Slack, Discord,
    /// WeCom, DingTalk, etc.) via `contributes.imChannels`.
    Plugin,
}

impl ImChannelKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Lark => "lark",
            Self::Plugin => "plugin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "telegram" => Some(Self::Telegram),
            "lark" => Some(Self::Lark),
            "plugin" => Some(Self::Plugin),
            _ => None,
        }
    }
}

/// Non-secret channel configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImChannelConfig {
    Telegram(ImTelegramConfig),
    Lark(ImLarkConfig),
    Plugin(ImPluginChannelConfig),
}

impl ImChannelConfig {
    pub const fn kind(&self) -> ImChannelKind {
        match self {
            Self::Telegram(_) => ImChannelKind::Telegram,
            Self::Lark(_) => ImChannelKind::Lark,
            Self::Plugin(_) => ImChannelKind::Plugin,
        }
    }
}

/// Configuration binding an IM channel to a connector plugin's
/// `contributes.imChannels` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImPluginChannelConfig {
    pub plugin_id: String,
    pub channel_id: String,
    #[serde(default)]
    pub chat_id: Option<String>,
    #[serde(default = "default_true")]
    pub require_mention_in_groups: bool,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImTelegramConfig {
    /// The chat the bot serves. Numeric ids and `@username` are both accepted.
    pub chat_id: String,
    #[serde(default)]
    pub topic_mode: bool,
    #[serde(default = "default_true")]
    pub require_mention_in_groups: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImLarkConfig {
    pub app_id: String,
    #[serde(default)]
    pub chat_id: Option<String>,
    #[serde(default)]
    pub transport: ImLarkTransport,
    /// Which Lark deployment hosts the app.
    ///
    /// The two are separate services with separate app registrations, not two
    /// names for one API: an app created at open.feishu.cn does not exist at
    /// open.larksuite.com. The tenant picks this once when the channel is made.
    #[serde(default)]
    pub region: ImLarkRegion,
}

impl ImLarkConfig {
    /// The API root for this app's deployment.
    pub const fn api_base(&self) -> &'static str {
        self.region.api_base()
    }
}

/// The two Lark deployments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImLarkRegion {
    /// 飞书, the mainland deployment.
    #[default]
    Feishu,
    /// Lark, the international deployment.
    Lark,
}

impl ImLarkRegion {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::Lark => "lark",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "feishu" | "cn" => Some(Self::Feishu),
            "lark" | "intl" => Some(Self::Lark),
            _ => None,
        }
    }

    pub const fn api_base(self) -> &'static str {
        match self {
            Self::Feishu => "https://open.feishu.cn",
            Self::Lark => "https://open.larksuite.com",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImLarkTransport {
    #[default]
    LongConnection,
    Webhook,
}

/// A serializable projection of [`SessionRuntimeSelection`].
///
/// `SessionRuntimeSelection` deliberately does not implement `Serialize`; this
/// is the durable shape a channel stores for `/new`, converted at use time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImSessionDefaults {
    pub workspace_root: String,
    pub workspace_mode: WorkspaceMode,
    pub agent_id: AgentId,
    pub auth_source: RuntimeAuthSource,
    pub model: RuntimeModelSelection,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub mode_id: Option<String>,
    #[serde(default)]
    pub config_values: BTreeMap<String, String>,
}

impl ImSessionDefaults {
    pub fn runtime_selection(&self) -> SessionRuntimeSelection {
        SessionRuntimeSelection {
            agent_id: self.agent_id.clone(),
            auth_source: self.auth_source.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
            mode_id: self.mode_id.clone(),
            config_values: self.config_values.clone(),
        }
    }
}

/// The full persisted envelope behind `im_channels.config_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelConfigEnvelope {
    pub schema_version: u32,
    pub config: ImChannelConfig,
    #[serde(default)]
    pub default_session: Option<ImSessionDefaults>,
}

impl ImChannelConfigEnvelope {
    pub fn new(config: ImChannelConfig) -> Self {
        Self {
            schema_version: 1,
            config,
            default_session: None,
        }
    }
}

/// A create request from the settings page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelDraft {
    pub display_name: String,
    pub config: ImChannelConfig,
    #[serde(default)]
    pub default_session: Option<ImSessionDefaults>,
    #[serde(default)]
    pub event_filter: Vec<String>,
    #[serde(default)]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelEnabledRequest {
    pub channel_id: ImChannelId,
    pub enabled: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelSecretUpdateRequest {
    pub channel_id: ImChannelId,
    pub bot_token: String,
}

impl std::fmt::Debug for ImChannelSecretUpdateRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ImChannelSecretUpdateRequest")
            .field("channel_id", &self.channel_id)
            .field("bot_token", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelDefaultSessionUpdate {
    pub channel_id: ImChannelId,
    pub default_session: Option<ImSessionDefaults>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelEventFilterUpdate {
    pub channel_id: ImChannelId,
    pub event_filter: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelLocaleUpdate {
    pub channel_id: ImChannelId,
    pub locale: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelAppSecretUpdateRequest {
    pub channel_id: ImChannelId,
    pub app_secret: String,
}

impl std::fmt::Debug for ImChannelAppSecretUpdateRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ImChannelAppSecretUpdateRequest")
            .field("channel_id", &self.channel_id)
            .field("app_secret", &"<redacted>")
            .finish()
    }
}

/// The event ids an IM channel may forward. `None`/empty means the default set.
///
/// Tool progress is no longer one of them: the live progress line always
/// labels what a turn is doing, so there is nothing left for the id to gate.
pub const DEFAULT_IM_EVENT_FILTER: &[&str] = &[
    "turn_complete",
    "turn_failed",
    "permission_request",
    "permission_resolution",
    "elicitation_request",
    "elicitation_resolution",
    "error",
    "needs_input",
];

/// The id the UI uses for an event in its filter checklist.
pub const IM_EVENT_FILTER_IDS: &[&str] = &[
    "turn_complete",
    "turn_failed",
    "permission_request",
    "permission_resolution",
    "elicitation_request",
    "elicitation_resolution",
    "error",
    "needs_input",
    "user_prompt_sent",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImPrincipalStatus {
    Pending,
    Active,
    Revoked,
}

impl ImPrincipalStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "active" => Some(Self::Active),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImPrincipalSummary {
    pub principal_id: ImPrincipalId,
    pub channel_id: ImChannelId,
    pub external_user_id: String,
    pub display_name: String,
    pub status: ImPrincipalStatus,
    pub paired_at_ms: Option<i64>,
    pub last_seen_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImBindingStatus {
    Active,
    Paused,
    Stale,
    Revoked,
}

impl ImBindingStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Stale => "stale",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "stale" => Some(Self::Stale),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

/// Target entity bound to an external IM conversation or thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum ImBindingTarget {
    Session(VibexSessionId),
    Bot(crate::ids::BotId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBindingSummary {
    pub binding_id: ImBindingId,
    pub channel_id: ImChannelId,
    pub external_chat_id: String,
    pub thread_key: String,
    pub thread_kind: Option<String>,
    pub session_id: VibexSessionId,
    #[serde(default)]
    pub target_bot_id: Option<crate::ids::BotId>,
    pub status: ImBindingStatus,
    pub title: Option<String>,
    pub last_delivered_sequence: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImChannelState {
    Disabled,
    Starting,
    Connected,
    Degraded,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelErrorView {
    pub code: String,
    pub message: String,
    pub retry_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelStatus {
    pub state: ImChannelState,
    pub since_ms: i64,
    pub last_inbound_at_ms: Option<i64>,
    pub last_outbound_at_ms: Option<i64>,
    pub pending_outbox: usize,
    pub consecutive_failures: u32,
    pub last_error: Option<ImChannelErrorView>,
    pub generation: u64,
}

impl Default for ImChannelStatus {
    fn default() -> Self {
        Self {
            state: ImChannelState::Disabled,
            since_ms: crate::time::unix_timestamp_ms(),
            last_inbound_at_ms: None,
            last_outbound_at_ms: None,
            pending_outbox: 0,
            consecutive_failures: 0,
            last_error: None,
            generation: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelSummary {
    pub channel_id: ImChannelId,
    pub display_name: String,
    pub kind: ImChannelKind,
    pub enabled: bool,
    /// Whether every required secret is present.
    pub configured: bool,
    #[serde(default)]
    pub default_session: Option<ImSessionDefaults>,
    pub event_filter: Vec<String>,
    pub locale: Option<String>,
    pub status: ImChannelStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImChannelTestReport {
    pub ok: bool,
    pub bot_name: Option<String>,
    pub chat_title: Option<String>,
    pub warnings: Vec<String>,
}

/// Where a pairing code may be claimed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImPairingScope {
    /// A direct message. The default, because a group code is a deliberate
    /// choice: whoever sees it in the group can claim it.
    #[default]
    Direct,
    /// One named group chat. A code minted this way is refused anywhere else.
    Group,
}

impl ImPairingScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "dm",
            Self::Group => "group",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dm" => Some(Self::Direct),
            "group" => Some(Self::Group),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImPairingRequest {
    pub channel_id: ImChannelId,
    pub ttl_ms: Option<u32>,
    #[serde(default)]
    pub scope: ImPairingScope,
    /// Required when `scope` is [`ImPairingScope::Group`].
    #[serde(default)]
    pub target_chat_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImPairingCodeInfo {
    pub channel_id: ImChannelId,
    pub code: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImSecretKind {
    BotToken,
    AppSecret,
}

impl ImSecretKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BotToken => "bot_token",
            Self::AppSecret => "app_secret",
        }
    }
}

fn default_true() -> bool {
    true
}

/// One pickable value in a chat-side runtime picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImRuntimeChoice {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub current: bool,
}

/// One pickable Agent.
///
/// The source and model that come with it are a starting point, not part of
/// what the button asks: `/agent` switches Agent, and `/provider` and `/model`
/// adjust the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImRuntimeAgentChoice {
    pub agent_id: AgentId,
    pub auth_source: RuntimeAuthSource,
    pub model: RuntimeModelSelection,
    /// The Agent's own name.
    pub agent_label: String,
    #[serde(default)]
    pub current: bool,
}

/// One credential source the current Agent can run under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImRuntimeProviderChoice {
    pub auth_source: RuntimeAuthSource,
    /// The model this source would start from.
    pub model: RuntimeModelSelection,
    pub label: String,
    #[serde(default)]
    pub current: bool,
}

/// What a chat may change about a bound session, read from the runtime catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImRuntimeOptions {
    /// Revisions the mutation has to echo back, so a stale button loses.
    pub session_revision: i64,
    pub selection_revision: i64,
    pub current: SessionRuntimeSelection,
    pub agent_label: String,
    pub model_label: String,
    #[serde(default)]
    pub effort_label: Option<String>,
    #[serde(default)]
    pub mode_label: Option<String>,
    #[serde(default)]
    pub agents: Vec<ImRuntimeAgentChoice>,
    #[serde(default)]
    pub providers: Vec<ImRuntimeProviderChoice>,
    #[serde(default)]
    pub models: Vec<ImRuntimeChoice>,
    #[serde(default)]
    pub efforts: Vec<ImRuntimeChoice>,
    #[serde(default)]
    pub modes: Vec<ImRuntimeChoice>,
}
