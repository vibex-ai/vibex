use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::acp_catalog::{
    AcpAgentCatalogEntry, acp_agent_catalog_entries, acp_agent_verified_version,
};
use crate::error::{VibexError, VibexResult};
use crate::provider::{ProviderBindingMetadata, ProviderKind};

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentId(String);

impl AgentId {
    pub fn parse(value: impl Into<String>) -> VibexResult<Self> {
        let value = value.into();
        if is_valid_agent_id(&value) {
            Ok(Self(value))
        } else {
            Err(
                VibexError::validation("invalid_agent_id", "agent id must be lowercase kebab-case")
                    .with_diagnostic("agentId", value),
            )
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AgentId {
    type Err = VibexError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for AgentId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AgentId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeKind {
    Acp,
}

impl AgentRuntimeKind {
    pub const fn provider_kind(self) -> ProviderKind {
        ProviderKind::Acp
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSourceKind {
    Builtin,
    Catalog,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentInstallStatus {
    Unknown,
    Installed,
    Missing,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentManagedDistributionKind {
    Binary,
    Npm,
    Uvx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentManagedInstallStatus {
    External,
    NotInstalled,
    Installing,
    Installed,
    UpdateAvailable,
    Upgrading,
    Failed,
    Uninstalling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentManagedInstallStage {
    ResolvingRelease,
    DownloadingPackage,
    ExtractingAndVerifying,
    ProbingRuntime,
}

impl AgentManagedInstallStage {
    pub fn step_index(self) -> usize {
        match self {
            Self::ResolvingRelease => 0,
            Self::DownloadingPackage => 1,
            Self::ExtractingAndVerifying => 2,
            Self::ProbingRuntime => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentManagedInstallActivity {
    ResolvingRelease,
    DownloadingNodeRuntime,
    ExtractingNodeRuntime,
    DownloadingUvRuntime,
    ExtractingUvRuntime,
    DownloadingPackage,
    InstallingNpmPackages,
    CreatingPythonEnvironment,
    InstallingPythonPackages,
    ExtractingAndVerifying,
    ConfiguringRuntime,
    ProbingRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentManagedInstallProgress {
    pub stage: AgentManagedInstallStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<AgentManagedInstallActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloaded_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentManagedInstallState {
    pub managed: bool,
    pub status: AgentManagedInstallStatus,
    pub distribution_kind: Option<AgentManagedDistributionKind>,
    pub installed_version: Option<String>,
    pub available_version: Option<String>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub updated_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<AgentManagedInstallProgress>,
}

impl AgentManagedInstallState {
    pub fn external() -> Self {
        Self {
            managed: false,
            status: AgentManagedInstallStatus::External,
            distribution_kind: None,
            installed_version: None,
            available_version: None,
            last_error_code: None,
            last_error_message: None,
            updated_at_ms: None,
            progress: None,
        }
    }

    pub fn not_installed() -> Self {
        Self {
            managed: true,
            status: AgentManagedInstallStatus::NotInstalled,
            distribution_kind: None,
            installed_version: None,
            available_version: None,
            last_error_code: None,
            last_error_message: None,
            updated_at_ms: None,
            progress: None,
        }
    }

    pub fn has_usable_installation(&self) -> bool {
        matches!(
            self.status,
            AgentManagedInstallStatus::Installed | AgentManagedInstallStatus::UpdateAvailable
        ) && self.installed_version.is_some()
    }

    /// The Adapter version this installation can be rolled back to — Vibex's
    /// own catalog pin — or `None` when there is nothing to roll back to.
    ///
    /// Three things have to hold, and each rules out a different offer. The
    /// installation must be usable, because reinstalling from scratch already
    /// goes through Install. The recorded distribution must install an exact
    /// version: a binary distribution carries one release archive URL with no
    /// version to swap, and an Agent Vibex does not pin has no verified
    /// version at all. Finally the pin must differ from what is installed,
    /// because reinstalling the same version is not a rollback.
    ///
    /// This is derived rather than stored so a snapshot can never carry a
    /// rollback offer that the catalog has since moved past.
    pub fn rollback_version(&self, agent_id: &AgentId) -> Option<&'static str> {
        if !self.has_usable_installation() {
            return None;
        }
        if !matches!(
            self.distribution_kind,
            Some(AgentManagedDistributionKind::Npm | AgentManagedDistributionKind::Uvx)
        ) {
            return None;
        }
        let verified = acp_agent_verified_version(agent_id.as_str())?;
        (self.installed_version.as_deref() != Some(verified)).then_some(verified)
    }
}

impl Default for AgentManagedInstallState {
    fn default() -> Self {
        Self::external()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConfigStatus {
    Unknown,
    Configured,
    NeedsConfiguration,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeStatus {
    Unknown,
    Ready,
    Unavailable,
    Disabled,
    ProbeFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCommandConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDefinition {
    pub id: AgentId,
    pub label: String,
    pub description: Option<String>,
    pub runtime_kind: AgentRuntimeKind,
    pub source_kind: AgentSourceKind,
    pub default_enabled: bool,
    pub order_index: i64,
    pub command: Option<AgentCommandConfig>,
    pub env: BTreeMap<String, String>,
    pub params: serde_json::Value,
    pub modes: Vec<String>,
    pub capability_hints: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentProgramPreference {
    /// Prefer a user-installed local CLI/adapter first, falling back to Vibex's managed copy.
    #[default]
    PreferUser,
    /// Prefer Vibex's managed copy first, falling back to a user-installed binary if unavailable.
    PreferManaged,
    /// Honor the explicit user-configured command verbatim without managed override.
    CustomCommand,
}

impl AgentProgramPreference {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PreferUser => "prefer_user",
            Self::PreferManaged => "prefer_managed",
            Self::CustomCommand => "custom_command",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value.trim() {
            "prefer_managed" => Self::PreferManaged,
            "custom_command" => Self::CustomCommand,
            _ => Self::PreferUser,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliInstallMethod {
    Homebrew,
    NpmGlobal,
    PnpmGlobal,
    UvTool,
    Cargo,
    Scoop,
    Winget,
    VendorScript,
    SystemPath,
    VibexManaged,
    #[default]
    Unknown,
}

impl CliInstallMethod {
    /// Returns a read-only user-runnable shell command to upgrade an installed
    /// user CLI without Vibex mutating global user package managers.
    pub fn upgrade_command(self, agent_id: &str) -> Option<String> {
        let (brew_pkg, npm_pkg, uv_pkg, vendor_cmd) = match agent_id {
            "claude" => (
                Some("claude-code"),
                Some("@anthropic-ai/claude-code"),
                None,
                Some("claude update"),
            ),
            "codex" => (Some("codex"), Some("@openai/codex"), None, None),
            "gemini" => (Some("gemini-cli"), Some("@google/gemini-cli"), None, None),
            "opencode" => (
                Some("opencode"),
                Some("opencode-ai"),
                None,
                Some("opencode upgrade"),
            ),
            "kimi" => (None, Some("@moonshot-ai/kimi-code"), Some("kimi-cli"), None),
            "cline" => (None, Some("cline"), None, None),
            "copilot" => (Some("gh"), Some("@github/copilot"), None, None),
            "cursor" => (Some("cursor-cli"), None, None, Some("cursor-agent update")),
            "devin" => (None, Some("devin"), None, None),
            "grok" => (None, Some("@vibe-kit/grok-cli"), None, None),
            "hermes" => (None, None, Some("hermes-agent"), None),
            "jcode" => (None, None, None, Some("jcode update")),
            "pi" => (None, Some("@earendil-works/pi-coding-agent"), None, None),
            "codebuddy-code" => (None, Some("@tencent-ai/codebuddy-code"), None, None),
            _ => (None, None, None, None),
        };
        match self {
            Self::Homebrew => brew_pkg.map(|pkg| format!("brew upgrade {pkg}")),
            Self::NpmGlobal => npm_pkg.map(|pkg| format!("npm install -g {pkg}@latest")),
            Self::PnpmGlobal => npm_pkg.map(|pkg| format!("pnpm add -g {pkg}@latest")),
            Self::UvTool => uv_pkg.map(|pkg| format!("uv tool upgrade {pkg}")),
            Self::Cargo => Some(format!("cargo install {agent_id}")),
            Self::Scoop => brew_pkg.map(|pkg| format!("scoop update {pkg}")),
            Self::Winget => brew_pkg.map(|pkg| format!("winget upgrade {pkg}")),
            Self::VendorScript => vendor_cmd.map(ToString::to_string),
            Self::SystemPath | Self::VibexManaged | Self::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLaunchClass {
    /// Agent CLI speaks ACP directly (e.g. `gemini --acp`, `opencode acp`, `kimi acp`).
    NativeAcp,
    /// Agent uses an official ACP adapter bridging a user CLI (e.g. `claude`, `codex`).
    AdapterBridgedCli,
    /// Agent uses a dedicated companion ACP server binary (e.g. `zcode-acp-server`, `pi-acp`).
    CompanionAcpServer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResolvedAgentProgramOrigin {
    #[serde(rename_all = "camelCase")]
    UserCli {
        binary_path: String,
        #[serde(default)]
        version: Option<String>,
        #[serde(default)]
        install_method: CliInstallMethod,
    },
    #[serde(rename_all = "camelCase")]
    UserCliWithManagedAdapter {
        cli_path: String,
        #[serde(default)]
        cli_version: Option<String>,
        #[serde(default)]
        cli_install_method: CliInstallMethod,
        adapter_path: String,
        #[serde(default)]
        adapter_version: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    ManagedCopy {
        binary_path: String,
        #[serde(default)]
        version: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Custom { command: String },
    #[serde(rename_all = "camelCase")]
    Unavailable { reason: String },
}

impl ResolvedAgentProgramOrigin {
    pub fn is_available(&self) -> bool {
        !matches!(self, Self::Unavailable { .. })
    }

    pub fn is_user_backed(&self) -> bool {
        matches!(
            self,
            Self::UserCli { .. } | Self::UserCliWithManagedAdapter { .. }
        )
    }

    pub fn binary_path(&self) -> Option<&str> {
        match self {
            Self::UserCli { binary_path, .. } => Some(binary_path.as_str()),
            Self::UserCliWithManagedAdapter { adapter_path, .. } => Some(adapter_path.as_str()),
            Self::ManagedCopy { binary_path, .. } => Some(binary_path.as_str()),
            Self::Custom { command } => Some(command.as_str()),
            Self::Unavailable { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    pub agent_id: AgentId,
    pub runtime_kind: AgentRuntimeKind,
    pub source_kind: AgentSourceKind,
    pub label_override: Option<String>,
    pub description_override: Option<String>,
    pub enabled: bool,
    pub order_index: i64,
    pub command: Option<AgentCommandConfig>,
    pub env: BTreeMap<String, String>,
    pub params: serde_json::Value,
    #[serde(default)]
    pub program_preference: AgentProgramPreference,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub deleted_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDiscoveryRecord {
    pub discovery_record_id: String,
    pub agent_id: AgentId,
    pub cwd_scope: String,
    pub install_status: AgentInstallStatus,
    pub config_status: AgentConfigStatus,
    pub runtime_status: AgentRuntimeStatus,
    pub binary_path: Option<String>,
    pub version: Option<String>,
    pub native_config_paths: Vec<String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
    pub diagnostics: Vec<ProviderBindingMetadata>,
    pub discovered_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSnapshotEntry {
    pub id: AgentId,
    pub label: String,
    pub description: Option<String>,
    pub runtime_kind: AgentRuntimeKind,
    pub source_kind: AgentSourceKind,
    pub added: bool,
    pub enabled: bool,
    pub order_index: i64,
    pub installed: bool,
    pub configured: bool,
    pub install_status: AgentInstallStatus,
    #[serde(default)]
    pub managed_install: AgentManagedInstallState,
    #[serde(default)]
    pub program_preference: AgentProgramPreference,
    #[serde(default)]
    pub resolved_origin: Option<ResolvedAgentProgramOrigin>,
    pub config_status: AgentConfigStatus,
    pub runtime_status: AgentRuntimeStatus,
    pub command: Option<AgentCommandConfig>,
    pub env: BTreeMap<String, String>,
    pub params: serde_json::Value,
    pub models: Vec<String>,
    pub modes: Vec<String>,
    pub capability_hints: Vec<String>,
    pub native_config_paths: Vec<String>,
    pub diagnostics: Vec<ProviderBindingMetadata>,
    pub discovered_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub deleted_at_ms: Option<i64>,
}

/// The page an Agent that is not installed can be installed from.
///
/// The authority publishes one for most Agents in the snapshot's own `params`,
/// which is the answer to prefer. The table under it is for the Agents whose
/// entry carries none: a reader looking at "missing" with an Install verb that
/// cannot run is a reader who needs the vendor's page, and the client can name
/// it from what it already has rather than sending them to a search engine.
///
/// This mirrors the desktop's rule; the two are kept in step by their tests
/// until the desktop is moved onto this one.
pub fn agent_install_url(agent: &AgentSnapshotEntry) -> Option<&str> {
    if let Some(install_url) = agent
        .params
        .get("installUrl")
        .and_then(serde_json::Value::as_str)
        .filter(|install_url| !install_url.trim().is_empty())
    {
        return Some(install_url);
    }
    let identity = format!(
        "{} {} {} {}",
        agent.id,
        agent.label,
        agent
            .command
            .as_ref()
            .map(|command| command.command.as_str())
            .unwrap_or_default(),
        agent.description.as_deref().unwrap_or_default(),
    )
    .to_ascii_lowercase();
    let compact = identity
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>();
    let tokens = identity
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    let has_token = |candidates: &[&str]| {
        candidates
            .iter()
            .any(|candidate| tokens.contains(candidate))
    };

    if compact.contains("opencode") || compact.contains("openaiopencode") {
        Some("https://opencode.ai/docs/")
    } else if compact.contains("codebuddy") {
        Some("https://www.codebuddy.ai/cli")
    } else if compact.contains("githubcopilot") || has_token(&["copilot"]) {
        Some("https://github.com/features/copilot/cli")
    } else if has_token(&["qwen", "tongyi", "dashscope"]) || compact.contains("qwencode") {
        Some("https://qwen.ai/qwencode")
    } else if has_token(&["gemini"]) || compact.contains("geminicli") {
        Some("https://geminicli.com/")
    } else if has_token(&["goose"]) {
        Some("https://goose-docs.ai/docs/getting-started/installation")
    } else if has_token(&["qoder"]) {
        Some("https://qoder.com/zh/cli")
    } else if has_token(&["kiro"]) {
        Some("https://kiro.dev/cli/")
    } else if has_token(&["cline"]) {
        Some("https://cline.bot/cli")
    } else if has_token(&["auggie", "augment", "augmentcode"]) {
        Some("https://www.augmentcode.com/product/cli")
    } else if has_token(&["amp", "ampcode", "sourcegraph"]) {
        Some("https://ampcode.com/manual")
    } else if has_token(&["claude", "anthropic"]) || compact.contains("claudecode") {
        Some("https://code.claude.com/docs/quickstart")
    } else if has_token(&["codex", "openai", "chatgpt"]) {
        Some("https://developers.openai.com/codex/cli")
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentListRequest {
    pub include_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentListResponse {
    pub agents: Vec<AgentSnapshotEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentCreateRequest {
    pub agent_id: AgentId,
    pub label: String,
    pub description: Option<String>,
    pub command: AgentCommandConfig,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgentDeleteRequest {
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdateConfigRequest {
    pub agent_id: AgentId,
    pub added: Option<bool>,
    pub enabled: Option<bool>,
    pub label_override: Option<String>,
    pub description_override: Option<String>,
    pub order_index: Option<i64>,
    pub command: Option<AgentCommandConfig>,
    pub env: Option<BTreeMap<String, String>>,
    pub params: Option<serde_json::Value>,
    #[serde(default)]
    pub program_preference: Option<AgentProgramPreference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRefreshSnapshotRequest {
    pub agent_id: AgentId,
    pub cwd_scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRefreshSnapshotResponse {
    pub agent: AgentSnapshotEntry,
}

/// Requests the one-time Agent-owned runtime option probe for one Agent.
///
/// The probe is what populates the Agent's runtime option snapshot; it is a
/// config mutation behind a read-shaped surface, so it carries no payload
/// beyond the Agent it targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRuntimeOptionProbeRequest {
    pub agent_id: AgentId,
}

/// Outcome of one Agent runtime option probe.
///
/// `probed` means the probe ran and rewrote the snapshot, `cached` means an
/// existing reusable snapshot was kept, and `failed` means the probe ran but
/// the Agent could not be reached.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRuntimeOptionProbeResult {
    pub probed_agent_ids: Vec<AgentId>,
    pub failed_agent_ids: Vec<AgentId>,
    pub cached_agent_ids: Vec<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCatalogListResponse {
    pub agents: Vec<AgentDefinition>,
}

/// Agents that are part of Vibex's user-facing catalog.
///
/// The ACP catalog intentionally contains more integrations than the product is
/// ready to expose. Keep this presentation policy separate from the runtime
/// catalog so hidden integrations remain available for development and probes.
///
/// The list is a value, not only a predicate, because a capability matrix has
/// to enumerate the Agents a reader can actually meet — including the ones that
/// follow the generic dialect and therefore appear in no deviation table.
pub const USER_VISIBLE_AGENT_IDS: &[&str] = &[
    "aider",
    "amp-acp",
    "antigravity",
    "auggie",
    "autodev",
    "autohand",
    "blackbox",
    "bob",
    "cagent",
    "claude",
    "cline",
    "codebuddy-code",
    "codewhale",
    "codex",
    "command-code",
    "copilot",
    "cortex-code",
    "corust-agent",
    "crow-cli",
    "crush",
    "cursor",
    "deepagents",
    "deepseek-harness",
    "devin",
    "dimcode",
    "dirac",
    "factory-droid",
    "fast-agent",
    "gemini",
    "gitlab-duo",
    "glm-acp-agent",
    "goose",
    "grok",
    "harn",
    "hermes",
    "jcode",
    "junie",
    "kilo",
    "kimchi",
    "kimi",
    "kiro",
    "minimax-code",
    "minion-code",
    "mistral-vibe",
    "muse-code",
    "nova",
    "omp",
    "openclaw",
    "opencode",
    "openhands",
    "pi",
    "poolside",
    "qoder",
    "qoder-cn",
    "qwen-code",
    "sigit",
    "stakpak",
    "trae",
    "vtcode",
    "zcode",
];

/// Returns whether an Agent is currently part of Vibex's user-facing catalog.
pub fn is_user_visible_agent(agent_id: &AgentId) -> bool {
    USER_VISIBLE_AGENT_IDS.contains(&agent_id.as_str())
}

/// Returns whether an Agent is visible in Vibex's user-facing surfaces.
///
/// Built-in Agents follow the curated `USER_VISIBLE_AGENT_IDS` rollout list,
/// while user-registered custom ACP Agents are always visible.
pub fn is_user_visible_agent_source(agent_id: &AgentId, source_kind: AgentSourceKind) -> bool {
    source_kind == AgentSourceKind::Custom || is_user_visible_agent(agent_id)
}

impl AgentDefinition {
    pub fn is_user_visible(&self) -> bool {
        is_user_visible_agent_source(&self.id, self.source_kind)
    }
}

/// Returns whether Vibex can import a Provider configuration for this Agent.
///
/// Native import reads CC Switch's provider table, and only these app types
/// have a Vibex-side projection today. The management surface hides the import
/// action for every other Agent so it cannot dead-end on
/// `provider_native_import_no_candidate`.
pub fn supports_native_provider_import(agent_id: &AgentId) -> bool {
    matches!(
        agent_id.as_str(),
        "claude" | "codex" | "gemini" | "hermes" | "opencode" | "pi" | "grok"
    )
}

/// Builds a runtime definition from a persisted custom Agent configuration.
/// Custom definitions deliberately use conservative ACP capabilities.
pub fn custom_agent_definition(config: &AgentConfig) -> Option<AgentDefinition> {
    if config.source_kind != AgentSourceKind::Custom || config.deleted_at_ms.is_some() {
        return None;
    }
    Some(AgentDefinition {
        id: config.agent_id.clone(),
        label: config
            .label_override
            .clone()
            .unwrap_or_else(|| config.agent_id.as_str().to_string()),
        description: config.description_override.clone(),
        runtime_kind: AgentRuntimeKind::Acp,
        source_kind: AgentSourceKind::Custom,
        default_enabled: config.enabled,
        order_index: config.order_index,
        command: config.command.clone(),
        env: config.env.clone(),
        params: config.params.clone(),
        modes: Vec::new(),
        capability_hints: vec![
            "acp_connection".to_string(),
            "agent_messages".to_string(),
            "tool_calls".to_string(),
        ],
    })
}

impl AgentSnapshotEntry {
    pub fn is_user_visible(&self) -> bool {
        is_user_visible_agent_source(&self.id, self.source_kind)
    }

    pub fn from_definition(
        definition: &AgentDefinition,
        config: Option<&AgentConfig>,
        discovery: Option<&AgentDiscoveryRecord>,
    ) -> Self {
        let added = config
            .map(|config| config.deleted_at_ms.is_none())
            .unwrap_or(definition.default_enabled);
        let enabled = config
            .map(|config| config.enabled)
            .unwrap_or(definition.default_enabled);
        let label = config
            .and_then(|config| config.label_override.clone())
            .unwrap_or_else(|| definition.label.clone());
        let description = config
            .and_then(|config| config.description_override.clone())
            .or_else(|| definition.description.clone());
        let runtime_kind = config
            .map(|config| config.runtime_kind)
            .unwrap_or(definition.runtime_kind);
        let command = config
            .and_then(|config| config.command.clone())
            .or_else(|| definition.command.clone());
        let env = config
            .map(|config| config.env.clone())
            .unwrap_or_else(|| definition.env.clone());
        let params = config
            .map(|config| config.params.clone())
            .unwrap_or_else(|| definition.params.clone());
        let order_index = config
            .map(|config| config.order_index)
            .unwrap_or(definition.order_index);
        let install_status = if !added {
            AgentInstallStatus::Disabled
        } else {
            discovery
                .map(|record| record.install_status)
                .unwrap_or(AgentInstallStatus::Unknown)
        };
        let config_status = if !added {
            AgentConfigStatus::Disabled
        } else {
            discovery
                .map(|record| record.config_status)
                .unwrap_or(AgentConfigStatus::Unknown)
        };
        let runtime_status = if !added {
            AgentRuntimeStatus::Disabled
        } else {
            discovery
                .map(|record| record.runtime_status)
                .unwrap_or(AgentRuntimeStatus::Unknown)
        };

        let program_preference = config
            .map(|config| config.program_preference)
            .unwrap_or_else(|| {
                if definition.source_kind == AgentSourceKind::Custom {
                    AgentProgramPreference::CustomCommand
                } else {
                    AgentProgramPreference::PreferUser
                }
            });

        Self {
            id: definition.id.clone(),
            label,
            description,
            runtime_kind,
            source_kind: config
                .map(|config| config.source_kind)
                .unwrap_or(definition.source_kind),
            added,
            enabled,
            order_index,
            installed: matches!(install_status, AgentInstallStatus::Installed),
            configured: matches!(config_status, AgentConfigStatus::Configured),
            install_status,
            managed_install: if acp_registry_agent_id(&definition.id).is_some() {
                AgentManagedInstallState::not_installed()
            } else {
                AgentManagedInstallState::external()
            },
            program_preference,
            resolved_origin: None,
            config_status,
            runtime_status,
            command,
            env,
            params,
            models: discovery
                .map(|record| record.models.clone())
                .unwrap_or_default(),
            modes: discovery
                .map(|record| record.modes.clone())
                .filter(|modes| !modes.is_empty())
                .unwrap_or_else(|| definition.modes.clone()),
            capability_hints: definition.capability_hints.clone(),
            native_config_paths: discovery
                .map(|record| record.native_config_paths.clone())
                .unwrap_or_default(),
            diagnostics: discovery
                .map(|record| record.diagnostics.clone())
                .unwrap_or_default(),
            discovered_at_ms: discovery.map(|record| record.discovered_at_ms),
            updated_at_ms: config.map(|config| config.updated_at_ms),
            deleted_at_ms: config.and_then(|config| config.deleted_at_ms),
        }
    }

    pub fn apply_managed_install_state(&mut self, state: AgentManagedInstallState) {
        if self.added && state.has_usable_installation() {
            self.installed = true;
            self.install_status = AgentInstallStatus::Installed;
        }
        self.managed_install = state;
    }
}

/// Classifies how a built-in Agent connects to ACP when resolving user-installed
/// vs Vibex-managed binaries.
pub fn builtin_agent_launch_class(agent_id: &AgentId) -> AgentLaunchClass {
    match agent_id.as_str() {
        "claude" | "codex" => AgentLaunchClass::AdapterBridgedCli,
        "zcode" | "pi" | "deepseek-harness" | "amp-acp" | "crush" | "aider" => {
            AgentLaunchClass::CompanionAcpServer
        }
        _ => AgentLaunchClass::NativeAcp,
    }
}

/// Candidate user-installed interactive/native CLI binary names for an Agent.
///
/// Used for CLI discovery, bridging an official ACP adapter onto a user's
/// existing CLI (`claude`, `codex`), and launching native terminal sessions.
pub fn builtin_agent_user_native_cli_names(agent_id: &AgentId) -> &'static [&'static str] {
    match agent_id.as_str() {
        "aider" => &["aider"],
        "amp-acp" => &["amp"],
        "antigravity" => &["agy", "antigravity"],
        "auggie" => &["auggie"],
        "autodev" => &["autodev", "xiuper"],
        "autohand" => &["autohand"],
        "blackbox" => &["blackbox"],
        "bob" => &["bob"],
        "cagent" => &["cagent", "docker-agent"],
        "claude" => &["claude"],
        "cline" => &["cline"],
        "codebuddy-code" => &["codebuddy"],
        "codewhale" => &["codewhale"],
        "codex" => &["codex"],
        "command-code" => &["cmd", "command-code", "commandcode"],
        "copilot" => &["copilot"],
        "cortex-code" => &["cortex"],
        "corust-agent" => &["corust-agent-acp"],
        "crow-cli" => &["crow-cli"],
        "crush" => &["crush"],
        "cursor" => &["cursor-agent", "agent"],
        "deepagents" => &["deepagents-acp", "deepagents"],
        "deepseek-harness" => &["dsh"],
        "devin" => &["devin"],
        "dimcode" => &["dimcode"],
        "dirac" => &["dirac-cli", "dirac"],
        "factory-droid" => &["droid"],
        "fast-agent" => &["fast-agent-acp", "fast-agent"],
        "gemini" => &["gemini"],
        "gitlab-duo" => &["duo", "gitlab-duo"],
        "glm-acp-agent" => &["glm-acp-agent"],
        "goose" => &["goose"],
        "grok" => &["grok"],
        "harn" => &["harn"],
        "hermes" => &["hermes"],
        "jcode" => &["jcode"],
        "junie" => &["junie"],
        "kilo" => &["kilo"],
        "kimchi" => &["kimchi"],
        "kimi" => &["kimi"],
        "kiro" => &["kiro-cli"],
        "minimax-code" => &["mcode", "code-acp"],
        "minion-code" => &["minion-code"],
        "mistral-vibe" => &["vibe", "vibe-acp"],
        "muse-code" => &["muse"],
        "nova" => &["nova"],
        "omp" => &["omp"],
        "openclaw" => &["openclaw"],
        "opencode" => &["opencode"],
        "openhands" => &["openhands"],
        "pi" => &["pi"],
        "poolside" => &["pool"],
        "qoder" => &["qodercli", "qoder"],
        "qoder-cn" => &["qoderclicn", "qodercn"],
        "qwen-code" => &["qwen"],
        "sigit" => &["sigit"],
        "stakpak" => &["stakpak"],
        "trae" => &["traecli", "traex"],
        "vtcode" => &["vtcode"],
        "zcode" => &["zcode"],
        _ => &[],
    }
}

/// Ordered candidate commands for launching a user-installed ACP executable for
/// a built-in Agent without going through `npx` or Vibex's managed directory.
///
/// For `AdapterBridgedCli` agents (`claude`, `codex`), these are the globally
/// installed ACP adapter binaries (`claude-agent-acp`, `codex-acp`), not the
/// interactive CLIs themselves. For `CompanionAcpServer` agents, these are the
/// dedicated ACP server executables (`agy_acp_server`, `zcode-acp-server`,
/// `pi-acp`, `deepseek-harness-acp`, `amp-acp`, `crush-acp`, `aider-acp`) so an
/// interactive TUI CLI is never mistakenly launched as an ACP server.
pub fn builtin_agent_user_acp_command_candidates(
    definition: &AgentDefinition,
) -> Vec<AgentCommandConfig> {
    let cmd = |binary: &str, args: &[&str]| AgentCommandConfig {
        command: binary.to_string(),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
    };
    match definition.id.as_str() {
        "aider" => vec![cmd("aider-acp", &[])],
        "amp-acp" => vec![cmd("amp-acp", &[])],
        "antigravity" => vec![
            cmd("agy", &["acp"]),
            cmd("antigravity", &["acp"]),
            cmd("agy_acp_server", &[]),
            cmd("agy_acp_server.par", &[]),
        ],
        "auggie" => vec![cmd("auggie", &["--acp"])],
        "autodev" => vec![cmd("autodev", &["acp"]), cmd("xiuper", &["acp"])],
        "autohand" => vec![cmd("autohand", &["--acp"])],
        "blackbox" => vec![cmd("blackbox", &["--experimental-acp"])],
        "bob" => vec![cmd("bob", &["acp"])],
        "cagent" => vec![
            cmd("docker-agent", &["serve", "acp"]),
            cmd("cagent", &["serve", "acp"]),
            cmd("cagent", &["acp"]),
            cmd("docker", &["agent", "serve", "acp"]),
        ],
        "claude" => vec![cmd("claude-agent-acp", &[])],
        "cline" => vec![cmd("cline", &["--acp"])],
        "codebuddy-code" => vec![cmd("codebuddy", &["--acp"])],
        "codewhale" => vec![cmd("codewhale", &["serve", "--acp"])],
        "codex" => vec![cmd("codex-acp", &[])],
        "command-code" => vec![
            cmd("cmd", &["acp"]),
            cmd("command-code", &["acp"]),
            cmd("commandcode", &["acp"]),
        ],
        "copilot" => vec![cmd("copilot", &["--acp"])],
        "cortex-code" => vec![cmd("cortex", &["acp", "serve"])],
        "corust-agent" => vec![cmd("corust-agent-acp", &[])],
        "crow-cli" => vec![cmd("crow-cli", &["acp"])],
        "crush" => vec![cmd("crush-acp", &[])],
        "cursor" => vec![cmd("cursor-agent", &["acp"]), cmd("agent", &["acp"])],
        "deepagents" => vec![cmd("deepagents-acp", &[])],
        "deepseek-harness" => vec![cmd("deepseek-harness-acp", &[])],
        "devin" => vec![cmd("devin", &["acp"])],
        "dimcode" => vec![cmd("dimcode", &["acp"])],
        "dirac" => vec![cmd("dirac-cli", &["--acp"]), cmd("dirac", &["--acp"])],
        "factory-droid" => vec![cmd("droid", &["exec", "--output-format", "acp-daemon"])],
        "fast-agent" => vec![cmd("fast-agent-acp", &["-x"])],
        "gemini" => vec![cmd("gemini", &["--acp"])],
        "gitlab-duo" => vec![cmd("duo", &["acp"]), cmd("gitlab-duo", &["acp"])],
        "glm-acp-agent" => vec![cmd("glm-acp-agent", &[])],
        "goose" => vec![cmd("goose", &["acp"])],
        "grok" => vec![cmd("grok", &["--no-auto-update", "agent", "stdio"])],
        "harn" => vec![cmd("harn", &["serve", "acp"])],
        "hermes" => vec![cmd("hermes", &["acp"])],
        "jcode" => vec![cmd("jcode", &["--no-update", "--no-serverless", "acp"])],
        "junie" => vec![cmd("junie", &["--acp", "true"])],
        "kilo" => vec![cmd("kilo", &["acp"])],
        "kimchi" => vec![cmd("kimchi", &["--mode", "acp"])],
        "kimi" => vec![cmd("kimi", &["acp"])],
        "kiro" => vec![cmd("kiro-cli", &["acp"])],
        "minimax-code" => vec![cmd("code-acp", &["acp"]), cmd("mcode", &["acp"])],
        "minion-code" => vec![cmd("minion-code", &["acp"])],
        "mistral-vibe" => vec![cmd("vibe-acp", &[])],
        "muse-code" => vec![cmd("muse", &["acp"])],
        "nova" => vec![cmd("nova", &["acp"])],
        "omp" => vec![cmd("omp", &["acp"])],
        "openclaw" => vec![cmd("openclaw", &["acp"])],
        "opencode" => vec![cmd("opencode", &["acp"])],
        "openhands" => vec![cmd("openhands", &["acp"])],
        "pi" => vec![cmd("pi-acp", &[])],
        "poolside" => vec![cmd("pool", &["acp"])],
        "qoder" => vec![cmd("qodercli", &["--acp"]), cmd("qoder", &["--acp"])],
        "qoder-cn" => vec![cmd("qoderclicn", &["--acp"]), cmd("qodercn", &["--acp"])],
        "qwen-code" => vec![cmd("qwen", &["--acp", "--experimental-skills"])],
        "sigit" => vec![cmd("sigit", &[])],
        "stakpak" => vec![cmd("stakpak", &["acp"])],
        "trae" => vec![
            cmd("traecli", &["acp", "serve"]),
            cmd("traex", &["acp", "serve"]),
        ],
        "vtcode" => vec![cmd("vtcode", &["acp"])],
        "zcode" => vec![cmd("zcode-acp-server", &[])],
        _ => definition
            .command
            .iter()
            .filter(|command| {
                !matches!(
                    command.command.as_str(),
                    "npx" | "npx.cmd" | "uvx" | "uvx.exe"
                )
            })
            .cloned()
            .collect(),
    }
}

/// Maps Vibex's stable Agent ids onto managed ACP identities.
///
/// Most ids are upstream ACP Registry identities. CodeWhale, Hermes, Kiro,
/// TRAE, Qoder CN, OMP, OpenHands, Docker Agent, OpenClaw, Command Code,
/// AutoDev, and Crush use Vibex-owned latest-channel distributions when their
/// Registry entry is absent, stale, or not directly executable. Blackbox AI
/// and Aider use external user-installed binaries.
pub fn acp_registry_agent_id(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "antigravity" => return Some("antigravity-acp"),
        "claude" => return Some("claude-acp"),
        "codex" => return Some("codex-acp"),
        "zcode" => return Some("zcode-acp-server"),
        "deepseek-harness" => return Some("deepseek-harness-acp"),
        "copilot" => return Some("github-copilot-cli"),
        "grok" => return Some("grok-build"),
        "opencode" => return Some("opencode"),
        "pi" => return Some("pi-acp"),
        "codewhale" => return Some("codewhale"),
        "hermes" => return Some("hermes"),
        "jcode" => return Some("jcode"),
        "kiro" => return Some("kiro"),
        "trae" => return Some("trae"),
        "qoder-cn" => return Some("qoder-cn"),
        "omp" => return Some("omp"),
        "openhands" => return Some("openhands"),
        "cagent" => return Some("cagent"),
        "openclaw" => return Some("openclaw"),
        "command-code" => return Some("command-code"),
        "autodev" => return Some("autodev"),
        "crush" => return Some("crush"),
        "blackbox" | "aider" => return None,
        _ => {}
    }
    acp_agent_catalog_entries()
        .iter()
        .find(|entry| entry.id == agent_id.as_str())
        .map(|entry| entry.id)
}

impl From<ProviderKind> for AgentId {
    fn from(value: ProviderKind) -> Self {
        let id = match value {
            ProviderKind::Codex => "codex",
            ProviderKind::Claude => "claude",
            ProviderKind::Acp => "opencode",
        };
        Self(id.to_string())
    }
}

pub fn agent_id_for_provider_kind(provider_kind: ProviderKind) -> AgentId {
    AgentId::from(provider_kind)
}

pub fn builtin_agent_definitions() -> Vec<AgentDefinition> {
    let mut definitions = vec![
        AgentDefinition {
            id: AgentId::parse("claude").expect("builtin agent ids are valid"),
            label: "Claude Code".to_string(),
            description: Some("Claude Code connected through ACP".to_string()),
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Builtin,
            default_enabled: true,
            order_index: 10,
            command: Some(AgentCommandConfig {
                command: "claude-agent-acp".to_string(),
                args: Vec::new(),
            }),
            env: BTreeMap::new(),
            params: serde_json::json!({ "connection": "acp", "preset": "claude-agent-acp" }),
            modes: vec!["default".to_string()],
            capability_hints: vec![
                "agent_messages".to_string(),
                "tool_calls".to_string(),
                "permission_requests".to_string(),
                "slash_commands".to_string(),
                "skills".to_string(),
                "mcp".to_string(),
            ],
        },
        AgentDefinition {
            id: AgentId::parse("codex").expect("builtin agent ids are valid"),
            label: "Codex".to_string(),
            description: Some("Codex connected through ACP".to_string()),
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Builtin,
            default_enabled: true,
            order_index: 20,
            command: Some(AgentCommandConfig {
                command: "codex-acp".to_string(),
                args: Vec::new(),
            }),
            env: BTreeMap::new(),
            params: serde_json::json!({ "connection": "acp", "preset": "codex-acp" }),
            modes: vec!["default".to_string()],
            capability_hints: vec![
                "agent_messages".to_string(),
                "tool_calls".to_string(),
                "permission_requests".to_string(),
                "skills".to_string(),
                "mcp".to_string(),
            ],
        },
        AgentDefinition {
            id: AgentId::parse("zcode").expect("builtin agent ids are valid"),
            label: "ZCode".to_string(),
            description: Some(
                "ZCode connected through the managed zcode-acp-server bridge".to_string(),
            ),
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Builtin,
            default_enabled: false,
            order_index: 30,
            command: Some(AgentCommandConfig {
                command: "zcode-acp-server".to_string(),
                args: Vec::new(),
            }),
            env: BTreeMap::new(),
            params: serde_json::json!({ "connection": "acp", "preset": "zcode-acp-server" }),
            modes: vec!["default".to_string()],
            capability_hints: vec![
                "agent_messages".to_string(),
                "tool_calls".to_string(),
                "permission_requests".to_string(),
                "slash_commands".to_string(),
                "skills".to_string(),
                "mcp".to_string(),
            ],
        },
        AgentDefinition {
            id: AgentId::parse("opencode").expect("builtin agent ids are valid"),
            label: "OpenCode".to_string(),
            description: Some("OpenCode agent connected through ACP".to_string()),
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Builtin,
            default_enabled: false,
            order_index: 40,
            command: Some(AgentCommandConfig {
                command: "opencode".to_string(),
                args: vec!["acp".to_string()],
            }),
            env: BTreeMap::new(),
            params: serde_json::json!({ "connection": "acp", "preset": "opencode" }),
            modes: vec!["default".to_string()],
            capability_hints: vec![
                "agent_messages".to_string(),
                "tool_calls".to_string(),
                "permission_requests".to_string(),
                "acp_connection".to_string(),
            ],
        },
    ];
    definitions.extend(
        acp_agent_catalog_entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| acp_catalog_agent_definition(entry, 50 + index as i64 * 10)),
    );
    definitions
}

fn acp_catalog_agent_definition(entry: &AcpAgentCatalogEntry, order_index: i64) -> AgentDefinition {
    let (command, args) = entry
        .command
        .split_first()
        .expect("bundled ACP Agent commands are non-empty");
    let mut params = serde_json::json!({
        "connection": "acp",
        "preset": entry.preset_id,
        "version": entry.version,
        "installUrl": entry.install_url,
    });
    if let Some(supports_mcp_servers) = entry.supports_mcp_servers {
        params["supportsMcpServers"] = serde_json::Value::Bool(supports_mcp_servers);
    }

    AgentDefinition {
        id: AgentId::parse(entry.id).expect("builtin agent ids are valid"),
        label: entry.label.to_string(),
        description: Some(entry.description.to_string()),
        runtime_kind: AgentRuntimeKind::Acp,
        source_kind: AgentSourceKind::Catalog,
        default_enabled: false,
        order_index,
        command: Some(AgentCommandConfig {
            command: (*command).to_string(),
            args: args.iter().map(ToString::to_string).collect(),
        }),
        env: entry
            .env
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        params,
        modes: vec!["default".to_string()],
        capability_hints: vec![
            "agent_messages".to_string(),
            "tool_calls".to_string(),
            "permission_requests".to_string(),
            "acp_connection".to_string(),
        ],
    }
}

fn is_valid_agent_id(value: &str) -> bool {
    let len = value.len();
    if !(2..=80).contains(&len) {
        return false;
    }
    let bytes = value.as_bytes();
    if bytes.first() == Some(&b'-') || bytes.last() == Some(&b'-') {
        return false;
    }
    let mut last_dash = false;
    for byte in bytes {
        let valid = byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-';
        if !valid {
            return false;
        }
        if *byte == b'-' {
            if last_dash {
                return false;
            }
            last_dash = true;
        } else {
            last_dash = false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_id_accepts_lowercase_kebab_ids() {
        assert_eq!(AgentId::parse("claude").unwrap().as_str(), "claude");
        assert_eq!(AgentId::parse("open-code").unwrap().as_str(), "open-code");
    }

    #[test]
    fn agent_id_rejects_invalid_shapes() {
        for value in ["Claude", "open_code", "-bad", "bad-", "bad--id", ""] {
            assert!(AgentId::parse(value).is_err(), "{value}");
        }
    }

    #[test]
    fn builtin_online_agents_use_fixed_acp_adapter_commands() {
        let definitions = builtin_agent_definitions();
        assert!(
            definitions
                .iter()
                .all(|definition| definition.runtime_kind == AgentRuntimeKind::Acp)
        );
        for (agent_id, command, preset) in [
            ("claude", "claude-agent-acp", "claude-agent-acp"),
            ("codex", "codex-acp", "codex-acp"),
            ("zcode", "zcode-acp-server", "zcode-acp-server"),
        ] {
            let definition = definitions
                .iter()
                .find(|definition| definition.id.as_str() == agent_id)
                .unwrap();
            assert_eq!(
                definition.command.as_ref().unwrap().command,
                command,
                "{agent_id} must use its Compatibility Registry adapter binary"
            );
            assert_eq!(
                definition
                    .params
                    .get("preset")
                    .and_then(serde_json::Value::as_str),
                Some(preset)
            );
        }
    }

    #[test]
    fn builtin_agent_catalog_contains_all_generic_acp_agents() {
        let definitions = builtin_agent_definitions();
        let actual = definitions
            .iter()
            .map(|definition| definition.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let expected = USER_VISIBLE_AGENT_IDS
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(actual.len(), 60);
        assert_eq!(actual, expected);
    }

    #[test]
    fn generic_acp_agents_preserve_pinned_commands_and_environment() {
        let definitions = builtin_agent_definitions();
        for (agent_id, command, args) in [
            ("glm-acp-agent", "npx", &["-y", "glm-acp-agent@1.1.4"][..]),
            ("cursor", "cursor-agent", &["acp"][..]),
        ] {
            let definition = definitions
                .iter()
                .find(|definition| definition.id.as_str() == agent_id)
                .unwrap();
            let configured = definition.command.as_ref().unwrap();
            assert_eq!(configured.command, command);
            assert_eq!(configured.args, args);
        }

        let factory = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "factory-droid")
            .unwrap();
        assert_eq!(
            factory
                .env
                .get("DROID_DISABLE_AUTO_UPDATE")
                .map(String::as_str),
            Some("true")
        );
        assert_eq!(
            factory
                .env
                .get("FACTORY_DROID_AUTO_UPDATE_ENABLED")
                .map(String::as_str),
            Some("false")
        );
        assert_eq!(factory.params["supportsMcpServers"], false);
    }

    #[test]
    fn managed_registry_mapping_is_explicit_and_fail_closed() {
        assert_eq!(
            acp_registry_agent_id(&AgentId::parse("antigravity").unwrap()),
            Some("antigravity-acp")
        );
        assert_eq!(
            acp_registry_agent_id(&AgentId::parse("claude").unwrap()),
            Some("claude-acp")
        );
        assert_eq!(
            acp_registry_agent_id(&AgentId::parse("copilot").unwrap()),
            Some("github-copilot-cli")
        );
        assert_eq!(
            acp_registry_agent_id(&AgentId::parse("gemini").unwrap()),
            Some("gemini")
        );
        assert_eq!(
            acp_registry_agent_id(&AgentId::parse("pi").unwrap()),
            Some("pi-acp")
        );
        let registry_uvx_managed = "minion-code";
        assert_eq!(
            acp_registry_agent_id(&AgentId::parse(registry_uvx_managed).unwrap()),
            Some(registry_uvx_managed),
            "{registry_uvx_managed} must use its Registry uvx distribution"
        );
        for managed in ["crow-cli", "cursor", "devin", "junie", "stakpak", "vtcode"] {
            assert_eq!(
                acp_registry_agent_id(&AgentId::parse(managed).unwrap()),
                Some(managed),
                "{managed} must use its Registry binary distribution"
            );
        }
        for latest_managed in ["codewhale", "deepseek-harness", "hermes", "jcode", "kiro"] {
            assert_eq!(
                acp_registry_agent_id(&AgentId::parse(latest_managed).unwrap()),
                Some(if latest_managed == "deepseek-harness" {
                    "deepseek-harness-acp"
                } else {
                    latest_managed
                }),
                "{latest_managed} must use its Vibex-managed latest CLI distribution"
            );
        }
    }

    #[test]
    fn rollback_version_is_offered_only_where_an_exact_version_can_be_installed() {
        let agent = AgentId::parse("deepseek-harness").unwrap();
        let installed =
            |kind: AgentManagedDistributionKind, version: &str| AgentManagedInstallState {
                managed: true,
                status: AgentManagedInstallStatus::Installed,
                distribution_kind: Some(kind),
                installed_version: Some(version.to_string()),
                available_version: Some(version.to_string()),
                last_error_code: None,
                last_error_message: None,
                updated_at_ms: None,
                progress: None,
            };

        assert_eq!(
            installed(AgentManagedDistributionKind::Npm, "0.4.32").rollback_version(&agent),
            Some("0.4.44")
        );
        assert_eq!(
            installed(AgentManagedDistributionKind::Uvx, "0.4.32").rollback_version(&agent),
            Some("0.4.44")
        );
        assert_eq!(
            installed(AgentManagedDistributionKind::Npm, "0.4.44").rollback_version(&agent),
            None,
            "reinstalling the pinned version is not a rollback"
        );
        assert_eq!(
            installed(AgentManagedDistributionKind::Binary, "0.4.32").rollback_version(&agent),
            None,
            "a binary archive names one release and carries no version to swap"
        );

        let unpinned = AgentId::parse("devin").unwrap();
        assert_eq!(
            installed(AgentManagedDistributionKind::Npm, "1.0.0").rollback_version(&unpinned),
            None,
            "an Agent Vibex does not pin has no verified version"
        );
        let claude = AgentId::parse("claude").unwrap();
        assert_eq!(
            installed(AgentManagedDistributionKind::Npm, "0.119.2").rollback_version(&claude),
            Some(crate::provider_projection::CLAUDE_ADAPTER_VERSION),
            "built-in managed Claude npm installs can roll back to Vibex's verified adapter pin"
        );
        assert_eq!(
            installed(AgentManagedDistributionKind::Binary, "0.119.2").rollback_version(&claude),
            None
        );
        assert_eq!(
            AgentManagedInstallState::not_installed().rollback_version(&agent),
            None
        );
        assert_eq!(
            AgentManagedInstallState::external().rollback_version(&agent),
            None
        );
    }

    #[test]
    fn snapshots_expose_managed_install_ownership_before_installation() {
        let definitions = builtin_agent_definitions();
        let gemini = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "gemini")
            .unwrap();
        let cursor = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "cursor")
            .unwrap();
        let pi = definitions
            .iter()
            .find(|definition| definition.id.as_str() == "pi")
            .unwrap();
        let gemini = AgentSnapshotEntry::from_definition(gemini, None, None);
        let cursor = AgentSnapshotEntry::from_definition(cursor, None, None);
        let pi = AgentSnapshotEntry::from_definition(pi, None, None);
        assert!(gemini.managed_install.managed);
        assert_eq!(
            gemini.managed_install.status,
            AgentManagedInstallStatus::NotInstalled
        );
        assert!(cursor.managed_install.managed);
        assert_eq!(
            cursor.managed_install.status,
            AgentManagedInstallStatus::NotInstalled
        );
        assert!(pi.managed_install.managed);
        assert_eq!(
            pi.managed_install.status,
            AgentManagedInstallStatus::NotInstalled
        );
        for agent_id in ["codewhale", "hermes", "jcode", "kiro"] {
            let definition = definitions
                .iter()
                .find(|definition| definition.id.as_str() == agent_id)
                .unwrap();
            let snapshot = AgentSnapshotEntry::from_definition(definition, None, None);
            assert!(snapshot.managed_install.managed, "{agent_id}");
            assert_eq!(
                snapshot.managed_install.status,
                AgentManagedInstallStatus::NotInstalled,
                "{agent_id}"
            );
        }
    }

    #[test]
    fn user_visible_agent_policy_matches_the_supported_product_catalog() {
        let definitions = builtin_agent_definitions();
        let visible = definitions
            .iter()
            .filter(|definition| is_user_visible_agent(&definition.id))
            .map(|definition| definition.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let expected = USER_VISIBLE_AGENT_IDS
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(visible.len(), 60);
        assert_eq!(visible, expected);
        assert!(!is_user_visible_agent(
            &AgentId::parse("unlisted-builtin-agent").unwrap()
        ));
    }

    #[test]
    fn native_provider_import_policy_matches_the_importable_agent_catalog() {
        let definitions = builtin_agent_definitions();
        let importable = definitions
            .iter()
            .filter(|definition| supports_native_provider_import(&definition.id))
            .map(|definition| definition.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let expected = [
            "claude", "codex", "gemini", "grok", "hermes", "opencode", "pi",
        ]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(importable, expected);
        assert!(
            definitions
                .iter()
                .filter(|definition| !is_user_visible_agent(&definition.id))
                .all(|definition| !supports_native_provider_import(&definition.id)),
            "a hidden Agent must not advertise provider import"
        );
    }

    #[test]
    fn custom_agent_visibility_always_allows_custom_source_kind() {
        let custom_id = AgentId::parse("code-duck").unwrap();
        assert!(!is_user_visible_agent(&custom_id));
        assert!(is_user_visible_agent_source(
            &custom_id,
            AgentSourceKind::Custom
        ));
        assert!(!is_user_visible_agent_source(
            &custom_id,
            AgentSourceKind::Builtin
        ));

        let config = AgentConfig {
            agent_id: custom_id.clone(),
            runtime_kind: AgentRuntimeKind::Acp,
            source_kind: AgentSourceKind::Custom,
            label_override: Some("Code Duck".to_string()),
            description_override: None,
            enabled: true,
            order_index: 999,
            command: Some(AgentCommandConfig {
                command: "vibe-acp".to_string(),
                args: Vec::new(),
            }),
            env: BTreeMap::new(),
            params: serde_json::json!({"connection": "acp", "custom": true}),
            program_preference: AgentProgramPreference::CustomCommand,
            created_at_ms: 1,
            updated_at_ms: 1,
            deleted_at_ms: None,
        };
        let definition = custom_agent_definition(&config).expect("active custom definition");
        assert!(definition.is_user_visible());
        let snapshot = AgentSnapshotEntry::from_definition(&definition, Some(&config), None);
        assert!(snapshot.is_user_visible());
        assert_eq!(
            snapshot.program_preference,
            AgentProgramPreference::CustomCommand
        );
    }

    #[test]
    fn program_preference_defaults_to_prefer_user_and_roundtrips_db_strings() {
        assert_eq!(
            AgentProgramPreference::default(),
            AgentProgramPreference::PreferUser
        );
        for pref in [
            AgentProgramPreference::PreferUser,
            AgentProgramPreference::PreferManaged,
            AgentProgramPreference::CustomCommand,
        ] {
            assert_eq!(AgentProgramPreference::from_db_str(pref.as_str()), pref);
        }
        assert_eq!(
            AgentProgramPreference::from_db_str("unknown"),
            AgentProgramPreference::PreferUser
        );
    }

    #[test]
    fn builtin_launch_classes_cover_all_user_visible_agents() {
        let definitions = builtin_agent_definitions();
        for agent_id in USER_VISIBLE_AGENT_IDS {
            let id = AgentId::parse(*agent_id).unwrap();
            let def = definitions.iter().find(|d| d.id == id).unwrap();
            let candidates = builtin_agent_user_acp_command_candidates(def);
            assert!(
                !candidates.is_empty(),
                "{agent_id} must expose at least one user ACP candidate command"
            );
            assert!(
                !builtin_agent_user_native_cli_names(&id).is_empty(),
                "{agent_id} must expose at least one user native CLI binary name"
            );
        }
        assert_eq!(
            builtin_agent_launch_class(&AgentId::parse("claude").unwrap()),
            AgentLaunchClass::AdapterBridgedCli
        );
        assert_eq!(
            builtin_agent_launch_class(&AgentId::parse("codex").unwrap()),
            AgentLaunchClass::AdapterBridgedCli
        );
        assert_eq!(
            builtin_agent_launch_class(&AgentId::parse("pi").unwrap()),
            AgentLaunchClass::CompanionAcpServer
        );
        assert_eq!(
            builtin_agent_launch_class(&AgentId::parse("zcode").unwrap()),
            AgentLaunchClass::CompanionAcpServer
        );
        assert_eq!(
            builtin_agent_launch_class(&AgentId::parse("gemini").unwrap()),
            AgentLaunchClass::NativeAcp
        );
    }
}
