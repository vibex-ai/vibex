use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::net::IpAddr;
use url::{Host, Url};

use crate::{
    AgentAuthContextId, AgentAuthenticationOperationId, AgentId, ProviderProfileId,
    SessionConfigValue, SessionRuntimeFeature, TerminalAuthActionDescriptor, VibexSessionId,
};

/// Ephemeral environment variable carrying the capture directory for remote
/// Agent browser-launch handoff during a single authentication operation.
pub const VIBEX_AUTH_BROWSER_CAPTURE_DIR_ENV: &str = "VIBEX_AUTH_BROWSER_CAPTURE_DIR";

/// Internal-only directive passed through `AgentAuthenticateRequest.extra_env`
/// carrying a JSON-encoded command prefix (for example, macOS `sandbox-exec` +
/// auth exec wrapper) that `AcpRuntimeClient` strips before process spawn.
pub const VIBEX_AUTH_COMMAND_PREFIX_JSON_ENV: &str = "VIBEX_AUTH_COMMAND_PREFIX_JSON";

const MAX_REDIRECT_EXTRACT_DEPTH: usize = 2;
const MAX_EXTRACTED_OAUTH_URL_BYTES: usize = 16 * 1024;

const REDIRECT_QUERY_KEYS: &[&str] = &[
    "redirect_uri",
    "redirect_url",
    "callback_url",
    "callback",
    "return_to",
    "next",
    "continue",
    "continue_url",
    "login_redirect_uri",
    "success_url",
];

/// Product-level ACP authentication method. Protocol-specific payloads stay in
/// the ACP adapter; settings surfaces receive only safe fields they can render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthMethodKind {
    Agent,
    Environment,
    Terminal,
}

/// Describes where a successful authentication action leaves reusable
/// credentials. A method is an action, never a durable runtime identity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthMethodEffect {
    WritesAgentStateHome,
    RequiresProviderProfile,
    AgentManagedExternal,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthEnvironmentVariable {
    pub name: String,
    pub label: Option<String>,
    pub secret: bool,
    pub optional: bool,
    /// Whether the selected Provider Profile already owns a usable value for
    /// this exact environment key. The value itself never crosses this API.
    #[serde(default)]
    pub configured: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: AgentAuthMethodKind,
    #[serde(default)]
    pub effect: AgentAuthMethodEffect,
    pub environment: Vec<AgentAuthEnvironmentVariable>,
    pub credential_link: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthContextStatus {
    Unverified,
    Verifying,
    AuthenticationRequired,
    Authenticated,
    Unavailable,
}

/// High-level classification of how an Agent's local native credentials authenticate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAccountKind {
    Subscription,
    ApiKey,
    Gateway,
    ExternalCloud,
    Unknown,
}

/// Records which mechanism confirmed that an `AgentAuthContext` is authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthVerificationSource {
    AcpVerify,
    LocalConfigFastPath,
    OptimisticSession,
}

/// Indicates whether the captured host shell environment came from a real login
/// shell probe or fell back to the current process environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellEnvSource {
    LoginShell,
    FallbackProcessEnv,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContext {
    pub id: AgentAuthContextId,
    pub agent_id: AgentId,
    pub status: AgentAuthContextStatus,
    pub account_hint: Option<String>,
    pub authenticated_via_method: Option<String>,
    pub revision: i64,
    pub last_verified_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_kind: Option<AgentAccountKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_source: Option<AgentAuthVerificationSource>,
}

impl AgentAuthContext {
    /// Returns `true` when this account context is permitted to attempt launching
    /// an ACP session (confirmed `Authenticated`, or `Unverified` for optimistic
    /// first-turn launch that will promote on success or surface inline sign-in).
    pub fn allows_session_launch(&self) -> bool {
        matches!(
            self.status,
            AgentAuthContextStatus::Authenticated | AgentAuthContextStatus::Unverified
        )
    }

    /// Formats a concise non-secret summary combining discovered email/plan
    /// metadata when present, falling back to `account_hint`.
    pub fn display_account_summary(&self) -> Option<String> {
        let email = self
            .account_email
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let plan = self
            .plan_label
            .as_deref()
            .or(self.plan_tier.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty());
        match (email, plan) {
            (Some(email), Some(plan)) => Some(format!("{email} · {plan}")),
            (Some(email), None) => Some(email.to_string()),
            (None, Some(plan)) => Some(plan.to_string()),
            (None, None) => self
                .account_hint
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthenticationOperationState {
    Queued,
    DiscoveringMethods,
    Authenticating,
    AwaitingUser,
    Verifying,
    Succeeded,
    Failed,
    Cancelling,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthExecutionLocation {
    HostBrowser,
    ClientBrowserWithDeviceCode,
    HostTerminal,
    RemoteAttachableTerminal,
    #[default]
    CompletedOnHost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthBrowserHandoff {
    pub sequence: u64,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_path: Option<String>,
    pub captured_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthCallbackForwardRequest {
    pub operation_id: AgentAuthenticationOperationId,
    pub method: String,
    pub path_and_query: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthCallbackForwardResponse {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthenticationOperation {
    pub operation_id: AgentAuthenticationOperationId,
    pub auth_context_id: AgentAuthContextId,
    pub expected_context_revision: i64,
    pub method_id: String,
    pub state: AgentAuthenticationOperationState,
    pub error_code: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_handoff: Option<AgentAuthBrowserHandoff>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentModelDiscoverySource {
    DirectCatalog,
    SessionConfig,
    CompatibilityDescriptor,
    LiveSession,
    AgentDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthModelCatalogStatus {
    Unknown,
    Discovering,
    Available,
    AgentDefaultOnly,
    AuthenticationRequired,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthModelDescriptor {
    pub model_id: String,
    /// How the Agent names this Model.
    ///
    /// It is the Agent's own wording, which is what carries the account a
    /// Model is billed to when one id is served through more than one gateway;
    /// the model id stands in only when the Agent published no name.
    pub label: String,
    #[serde(default)]
    pub reasoning_efforts: Vec<SessionConfigValue>,
    #[serde(default)]
    pub modes: Vec<SessionConfigValue>,
    #[serde(default)]
    pub features: Vec<SessionRuntimeFeature>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthModelCatalogSnapshot {
    pub auth_context_id: AgentAuthContextId,
    pub auth_context_revision: i64,
    pub runtime_fingerprint: String,
    pub discovery_source: AgentModelDiscoverySource,
    pub status: AgentAuthModelCatalogStatus,
    pub models: Vec<AgentAuthModelDescriptor>,
    /// Whether every published model/default entry has model-scoped runtime
    /// controls. Older snapshots deserialize as incomplete and are refreshed.
    #[serde(default)]
    pub runtime_options_complete: bool,
    /// Whether the discovery that built this snapshot kept the names the Agent
    /// publishes for its Models.
    ///
    /// Older snapshots deserialize as incomplete and are refreshed as well: a
    /// catalog that replaced every name with its model id cannot say which
    /// account or plan a Model belongs to when one id is served by several.
    #[serde(default)]
    pub model_names_complete: bool,
    /// Runtime controls advertised for the semantic Agent-default model when
    /// the Agent does not enumerate concrete model ids.
    #[serde(default)]
    pub default_reasoning_efforts: Vec<SessionConfigValue>,
    #[serde(default)]
    pub default_modes: Vec<SessionConfigValue>,
    #[serde(default)]
    pub default_features: Vec<SessionRuntimeFeature>,
    pub last_success_at_ms: Option<i64>,
    pub last_attempt_at_ms: i64,
    pub last_error_code: Option<String>,
}

/// CAS-fenced request to authenticate the one default account owned by an
/// Agent. `method_id` selects an action only; it never becomes runtime identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextAuthenticateRequest {
    pub operation_id: AgentAuthenticationOperationId,
    pub auth_context_id: AgentAuthContextId,
    pub expected_context_revision: i64,
    pub method_id: String,
    /// When true, the caller is a remote client that owns the user's browser
    /// and expects the authority host to intercept browser launches and expose
    /// them as `AgentAuthenticationOperation.browser_handoff`.
    #[serde(default)]
    pub client_handles_browser: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextVerifyRequest {
    pub auth_context_id: AgentAuthContextId,
    pub expected_context_revision: i64,
    /// Present when verification completes an interactive authentication
    /// operation that previously returned an auth terminal.
    pub operation_id: Option<AgentAuthenticationOperationId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextCancelAuthenticationRequest {
    pub operation_id: AgentAuthenticationOperationId,
    pub auth_context_id: AgentAuthContextId,
    pub expected_context_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextRefreshModelsRequest {
    pub auth_context_id: AgentAuthContextId,
    pub expected_context_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextLogoutRequest {
    pub auth_context_id: AgentAuthContextId,
    pub expected_context_revision: i64,
    /// The caller must echo the current impact count after presenting it to
    /// the user. A concurrent session change therefore forces a new preview.
    pub confirmed_affected_session_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextLogoutPreview {
    pub context: AgentAuthContext,
    pub affected_session_ids: Vec<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextMutationResult {
    pub context: AgentAuthContext,
    pub model_catalog: Option<AgentAuthModelCatalogSnapshot>,
    #[serde(default)]
    pub affected_session_ids: Vec<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthContextAuthenticateResult {
    pub context: AgentAuthContext,
    pub operation: AgentAuthenticationOperation,
    #[serde(default)]
    pub execution_location: AgentAuthExecutionLocation,
    pub terminal: Option<TerminalAuthActionDescriptor>,
    pub model_catalog: Option<AgentAuthModelCatalogSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthStatus {
    Unknown,
    AuthenticationRequired,
    Authenticated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuthCatalog {
    pub agent_id: AgentId,
    pub methods: Vec<AgentAuthMethod>,
    pub supports_logout: bool,
    pub status: AgentAuthStatus,
    pub refreshed_at_ms: i64,
}

impl AgentAuthCatalog {
    /// Whether any advertised method can carry a credential change this client
    /// can actually drive. See [`AgentAuthMethod::is_client_drivable`].
    pub fn supports_reauthentication(&self) -> bool {
        self.methods
            .iter()
            .any(|method| method.is_client_drivable(&self.agent_id, self.supports_logout))
    }

    /// Whether the Agent advertises sign-in methods but none this client can
    /// act on, so its credentials live entirely outside Vibex.
    ///
    /// This gates an explanation, not an action: such an Agent still deserves an
    /// honest statement rather than a button that cannot do anything.
    pub fn is_externally_managed(&self) -> bool {
        !self.supports_reauthentication() && self.methods.iter().any(AgentAuthMethod::is_visible)
    }
}

impl AgentAuthMethod {
    /// Whether an Agent-account surface may list this method at all.
    ///
    /// `Environment` methods belong to a Provider Profile and are edited through
    /// the profile's credential fields, so they are not part of Agent sign-in.
    pub fn is_visible(&self) -> bool {
        self.effect != AgentAuthMethodEffect::RequiresProviderProfile
            && self.kind != AgentAuthMethodKind::Environment
    }

    /// Whether this method can carry a credential change the client can drive.
    ///
    /// A method kind is not evidence that the Agent will do anything. `Agent`
    /// kind only means the Agent handles authentication itself, and several
    /// Agents answer `authenticate` with an empty result and no side effect —
    /// `glm-acp-agent` documents exactly that, configuring its credential out of
    /// band instead. Offering "re-authenticate" for such a method runs a no-op
    /// and still reports success, which is worse than offering nothing.
    ///
    /// A method is drivable when the client itself can carry the sign-in:
    ///
    /// - `Terminal`: the catalog holds a login command, so the client opens a
    ///   terminal. This also covers Agents whose login is declared as an `Agent`
    ///   method with the reserved `_meta.terminal-auth` descriptor, because the
    ///   parser upgrades that shape to `Terminal` on the way in.
    /// - `supports_logout`: the Agent advertises a credential store it can
    ///   rewrite. Codex is the reference case — its `chat-gpt` method is `Agent`
    ///   kind with no terminal descriptor, but the adapter opens the browser
    ///   itself and blocks until the OAuth round trip finishes.
    /// - A verified host-browser pair: the Agent answers `authenticate` by
    ///   starting a browser flow. Cursor, Grok's `grok.com`, Gemini's
    ///   `oauth-personal`, Cline, CodeBuddy and Antigravity's OAuth methods are
    ///   the observed cases. They advertise no `logout`, so `supports_logout`
    ///   alone would hide a sign-in that genuinely works.
    ///
    /// `Environment` methods are excluded: they belong to a Provider Profile and
    /// are edited through the profile's credential fields, not through Agent
    /// sign-in.
    pub fn is_client_drivable(&self, agent_id: &AgentId, supports_logout: bool) -> bool {
        match self.kind {
            AgentAuthMethodKind::Terminal => true,
            AgentAuthMethodKind::Environment => false,
            AgentAuthMethodKind::Agent => {
                supports_logout
                    || crate::acp_agent_method_opens_host_browser(agent_id.as_str(), &self.id)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAuthenticateRequest {
    pub operation_id: AgentAuthenticationOperationId,
    pub agent_id: AgentId,
    pub provider_profile_id: Option<ProviderProfileId>,
    pub method_id: String,
    /// Ephemeral environment overrides injected only into this authentication
    /// attempt (for example, remote browser-launch interceptor shims).
    pub extra_env: Vec<(String, String)>,
    /// Ephemeral environment variable names unset only for this authentication
    /// attempt.
    pub extra_env_unsets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAuthenticationCancelRequest {
    pub operation_id: AgentAuthenticationOperationId,
    pub agent_id: AgentId,
}

/// Releases the adapter-side ownership for an interactive authentication
/// operation after its terminal has reached a final exit state. This is
/// separate from cancellation because a successful terminal must remain
/// available for verification and final-output inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAuthenticationCompleteRequest {
    pub operation_id: AgentAuthenticationOperationId,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAuthenticateResult {
    pub method_id: String,
    pub terminal: Option<TerminalAuthActionDescriptor>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentAuthEnvironmentValue {
    pub name: String,
    pub value: Option<String>,
    pub secret: bool,
    pub optional: bool,
    /// Explicit removal intent. A blank value without this flag preserves an
    /// existing credential reference, which keeps masked settings forms safe.
    pub clear: bool,
}

impl fmt::Debug for AgentAuthEnvironmentValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentAuthEnvironmentValue")
            .field("name", &self.name)
            .field(
                "has_value",
                &self.value.as_ref().is_some_and(|v| !v.is_empty()),
            )
            .field("secret", &self.secret)
            .field("optional", &self.optional)
            .field("clear", &self.clear)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AgentAuthEnvironmentUpdateRequest {
    pub agent_id: AgentId,
    pub provider_profile_id: ProviderProfileId,
    pub method_id: String,
    pub values: Vec<AgentAuthEnvironmentValue>,
}

impl fmt::Debug for AgentAuthEnvironmentUpdateRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentAuthEnvironmentUpdateRequest")
            .field("agent_id", &self.agent_id)
            .field("provider_profile_id", &self.provider_profile_id)
            .field("method_id", &self.method_id)
            .field("values", &self.values)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLogoutRequest {
    pub agent_id: AgentId,
    pub provider_profile_id: Option<ProviderProfileId>,
}

/// Recursively inspects an OAuth authorization URL (up to depth 2) to extract
/// the loopback callback port and path that the Agent's local callback server
/// is listening on.
pub fn extract_loopback_callback_target(url: &Url) -> Option<(u16, Option<String>)> {
    extract_loopback_callback_target_inner(url, 0)
}

fn extract_loopback_callback_target_inner(
    url: &Url,
    depth: usize,
) -> Option<(u16, Option<String>)> {
    for (key, value) in url.query_pairs() {
        let lowered = key.to_ascii_lowercase();
        if !REDIRECT_QUERY_KEYS.contains(&lowered.as_str()) {
            continue;
        }
        let Ok(candidate) = Url::parse(value.trim()) else {
            continue;
        };
        if let Some(target) = loopback_url_target(&candidate) {
            return Some(target);
        }
        if depth < MAX_REDIRECT_EXTRACT_DEPTH
            && matches!(candidate.scheme(), "http" | "https")
            && let Some(nested) = extract_loopback_callback_target_inner(&candidate, depth + 1)
        {
            return Some(nested);
        }
    }
    loopback_url_target(url)
}

fn loopback_url_target(url: &Url) -> Option<(u16, Option<String>)> {
    if url.scheme() != "http" {
        return None;
    }
    let host = url.host()?;
    if !is_loopback_host(&host) {
        return None;
    }
    let port = url.port()?;
    if port == 0 {
        return None;
    }
    let path = url.path().trim();
    let callback_path = if path.is_empty() {
        Some("/".to_string())
    } else {
        Some(path.to_string())
    };
    Some((port, callback_path))
}

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(ipv4) => IpAddr::V4(*ipv4).is_loopback(),
        Host::Ipv6(ipv6) => IpAddr::V6(*ipv6).is_loopback(),
    }
}

/// Returns true when `url` looks like an interactive Agent browser sign-in or
/// OAuth authorization URL (as opposed to static documentation, issue tracker,
/// or API-key management links printed in CLI banners).
pub fn is_interactive_oauth_browser_url(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if url.as_str().len() > MAX_EXTRACTED_OAUTH_URL_BYTES {
        return false;
    }
    if extract_loopback_callback_target(url).is_some() {
        return true;
    }

    let path_lower = url.path().to_ascii_lowercase();
    if [
        "/api-key",
        "/api-keys",
        "/apikey",
        "/apikeys",
        "/docs",
        "/documentation",
        "/pricing",
        "/billing",
        "/issues",
        "/releases",
        "/changelog",
    ]
    .iter()
    .any(|segment| path_lower.contains(segment))
    {
        return false;
    }

    let mut has_client_id = false;
    let mut has_oauth_param = false;
    let mut has_device_param = false;
    for (key, _) in url.query_pairs() {
        match key.to_ascii_lowercase().as_str() {
            "client_id" => has_client_id = true,
            "redirect_uri" | "redirect_url" | "response_type" | "code_challenge" | "state"
            | "scope" | "auth_code" => has_oauth_param = true,
            "user_code" | "device_code" => has_device_param = true,
            _ => {}
        }
    }
    if has_device_param || (has_client_id && has_oauth_param) {
        return true;
    }

    let host_lower = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let looks_like_auth_path = [
        "/oauth",
        "/authorize",
        "/login/device",
        "/device",
        "/activate",
        "/auth/login",
        "/sso/",
        "/signin",
    ]
    .iter()
    .any(|segment| path_lower.contains(segment));
    let known_auth_host = host_lower == "accounts.google.com"
        || host_lower == "auth.openai.com"
        || host_lower == "claude.ai"
        || host_lower == "console.anthropic.com"
        || host_lower == "github.com"
        || host_lower.starts_with("auth.")
        || host_lower.starts_with("login.")
        || host_lower.starts_with("accounts.")
        || host_lower.starts_with("oauth.");

    looks_like_auth_path && (known_auth_host || has_oauth_param)
}

/// Extracts interactive OAuth / browser-login URLs from raw Agent stderr,
/// stdout, or PTY output. Handles OSC 8 terminal hyperlinks, ANSI escape
/// sequences, and hard-wrapped PTY lines.
pub fn extract_oauth_urls_from_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();

    // 1. Extract intact URLs from OSC 8 hyperlinks before stripping escapes.
    for candidate in extract_osc8_hyperlink_urls(text) {
        push_if_oauth_url(&candidate, &mut seen, &mut out);
    }

    // 2. Strip ANSI escapes, unwrap hard-wrapped PTY URL lines, and scan.
    let cleaned = strip_ansi_sequences(text);
    let unwrapped = join_wrapped_url_lines(&cleaned);
    for candidate in scan_http_urls(&unwrapped) {
        push_if_oauth_url(candidate, &mut seen, &mut out);
    }

    out
}

fn push_if_oauth_url(raw: &str, seen: &mut BTreeSet<String>, out: &mut Vec<String>) {
    let trimmed = trim_trailing_url_punctuation(raw.trim());
    if trimmed.is_empty() || trimmed.len() > MAX_EXTRACTED_OAUTH_URL_BYTES {
        return;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return;
    };
    if !is_interactive_oauth_browser_url(&parsed) {
        return;
    }
    let normalized = parsed.to_string();
    if seen.insert(normalized.clone()) {
        out.push(normalized);
    }
}

fn extract_osc8_hyperlink_urls(text: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == 0x1b && bytes[i + 1] == b']' && bytes[i + 2] == b'8' && bytes[i + 3] == b';'
        {
            // Format: ESC ] 8 ; params ; uri (BEL | ESC \)
            let mut j = i + 4;
            while j < bytes.len() && bytes[j] != b';' && bytes[j] != 0x07 && bytes[j] != 0x1b {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b';' {
                let uri_start = j + 1;
                let mut uri_end = uri_start;
                while uri_end < bytes.len() {
                    if bytes[uri_end] == 0x07 {
                        break;
                    }
                    if bytes[uri_end] == 0x1b
                        && uri_end + 1 < bytes.len()
                        && bytes[uri_end + 1] == b'\\'
                    {
                        break;
                    }
                    uri_end += 1;
                }
                if uri_end > uri_start
                    && let Some(uri) = text.get(uri_start..uri_end)
                    && (uri.starts_with("http://") || uri.starts_with("https://"))
                {
                    urls.push(uri.to_string());
                }
                i = uri_end;
                continue;
            }
        }
        i += 1;
    }
    urls
}

fn strip_ansi_sequences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 >= bytes.len() {
                break;
            }
            match bytes[i + 1] {
                // CSI: ESC [ ... final byte 0x40..=0x7E
                b'[' => {
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                // OSC: ESC ] ... (BEL | ESC \)
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                // Other 2-byte escape sequence
                _ => {
                    i += 2;
                    continue;
                }
            }
        }
        if let Some(ch) = text[i..].chars().next() {
            if ch == '\r' {
                i += 1;
                continue;
            }
            if !ch.is_control() || ch == '\n' || ch == '\t' {
                out.push(ch);
            }
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn join_wrapped_url_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= 1 {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < lines.len() {
        let mut current = lines[idx].to_string();
        while idx + 1 < lines.len() && line_ends_with_active_url(&current) {
            let next = lines[idx + 1];
            if is_url_line_continuation(&current, next) {
                current.push_str(next);
                idx += 1;
            } else {
                break;
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&current);
        idx += 1;
    }
    out
}

fn line_ends_with_active_url(line: &str) -> bool {
    if line.is_empty() || line.ends_with(char::is_whitespace) {
        return false;
    }
    let Some(last_scheme) = line.rfind("https://").or_else(|| line.rfind("http://")) else {
        return false;
    };
    let tail = &line[last_scheme..];
    !tail.chars().any(char::is_whitespace)
}

fn is_url_line_continuation(prev: &str, next: &str) -> bool {
    if next.is_empty()
        || next.starts_with(char::is_whitespace)
        || next.starts_with("http://")
        || next.starts_with("https://")
    {
        return false;
    }
    let leading_token_end = next
        .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')'))
        .unwrap_or(next.len());
    let leading_token = &next[..leading_token_end];
    if leading_token.is_empty() || !leading_token.chars().all(is_url_body_char) {
        return false;
    }
    let has_url_query_markers = leading_token
        .chars()
        .any(|ch| matches!(ch, '&' | '=' | '%' | '/'));
    if has_url_query_markers {
        return true;
    }
    let prev_ended_mid_token = prev
        .chars()
        .last()
        .is_some_and(|ch| matches!(ch, '%' | '=' | '&' | '?' | '/' | ':' | '-' | '_'));
    if !next.contains(char::is_whitespace) && prev_ended_mid_token && !leading_token.ends_with('.')
    {
        return true;
    }
    !next.contains(char::is_whitespace)
        && prev.len() >= 72
        && !leading_token.ends_with('.')
        && (!leading_token
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_uppercase())
            || leading_token
                .chars()
                .any(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '_')))
}

fn scan_http_urls(text: &str) -> Vec<&str> {
    let mut urls = Vec::new();
    let mut offset = 0;
    while offset < text.len() {
        let rest = &text[offset..];
        let next_https = rest.find("https://");
        let next_http = rest.find("http://");
        let rel = match (next_https, next_http) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let start = offset + rel;
        let tail = &text[start..];
        let end_rel = tail
            .find(|ch: char| !is_url_body_char(ch))
            .unwrap_or(tail.len());
        let end = start + end_rel;
        urls.push(&text[start..end]);
        offset = end.max(start + 7);
    }
    urls
}

fn is_url_body_char(ch: char) -> bool {
    !ch.is_whitespace()
        && !ch.is_control()
        && !matches!(ch, '"' | '\'' | '<' | '>' | '`' | '{' | '}' | '|')
}

fn trim_trailing_url_punctuation(mut candidate: &str) -> &str {
    loop {
        let trimmed = candidate.trim_end_matches(|ch: char| {
            matches!(
                ch,
                '.' | ',' | ';' | ':' | '!' | ')' | ']' | '}' | '>' | '"' | '\''
            )
        });
        if trimmed.len() == candidate.len() {
            return candidate;
        }
        candidate = trimmed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_auth_debug_never_contains_credential_values() {
        let value = AgentAuthEnvironmentValue {
            name: "EXAMPLE_API_KEY".to_string(),
            value: Some("secret-value".to_string()),
            secret: true,
            optional: false,
            clear: false,
        };
        let request = AgentAuthEnvironmentUpdateRequest {
            agent_id: AgentId::parse("example-agent").unwrap(),
            provider_profile_id: ProviderProfileId::new(),
            method_id: "api-key".to_string(),
            values: vec![value],
        };

        let debug = format!("{request:?}");
        assert!(debug.contains("EXAMPLE_API_KEY"));
        assert!(debug.contains("has_value: true"));
        assert!(!debug.contains("secret-value"));
    }

    fn agent_method(id: &str) -> AgentAuthMethod {
        AgentAuthMethod {
            id: id.to_string(),
            name: id.to_string(),
            description: None,
            kind: AgentAuthMethodKind::Agent,
            effect: AgentAuthMethodEffect::WritesAgentStateHome,
            environment: Vec::new(),
            credential_link: None,
        }
    }

    fn catalog(
        agent: &str,
        methods: Vec<AgentAuthMethod>,
        supports_logout: bool,
    ) -> AgentAuthCatalog {
        AgentAuthCatalog {
            agent_id: AgentId::parse(agent).unwrap(),
            methods,
            supports_logout,
            status: AgentAuthStatus::Authenticated,
            refreshed_at_ms: 0,
        }
    }

    /// An `Agent` method is only a sign-in when the Agent's own `authenticate`
    /// actually starts one. Cursor, Grok's `grok.com`, Gemini's `oauth-personal`,
    /// Cline, CodeBuddy and Antigravity's OAuth methods open a browser but
    /// advertise no logout; treating "no logout" as "nothing to drive" hid a
    /// working sign-in and told the user the credential was managed elsewhere.
    #[test]
    fn host_browser_agents_are_drivable_without_advertising_logout() {
        for (agent, method) in [
            ("cursor", "cursor_login"),
            ("grok", "grok.com"),
            ("gemini", "oauth-personal"),
            ("cline", "cline"),
            ("codebuddy-code", "external"),
            ("antigravity", "oauth-personal"),
            ("devin", "devin-browser"),
        ] {
            let catalog = catalog(agent, vec![agent_method(method)], false);
            assert!(
                catalog.supports_reauthentication(),
                "{agent}/{method} opens a browser but was called undrivable"
            );
            assert!(
                !catalog.is_externally_managed(),
                "{agent}/{method} must not be explained as externally managed"
            );
        }
    }

    /// The no-op cases must keep failing closed, and the granularity is per
    /// method: inside one Agent, one method can open a browser while its
    /// sibling API-key method just reports a missing variable.
    #[test]
    fn methods_that_answer_without_a_sign_in_stay_external() {
        // zcode's bridge does not implement `authenticate` at all.
        let zcode = catalog("zcode", vec![agent_method("zcode-credentials")], false);
        assert!(!zcode.supports_reauthentication());
        assert!(zcode.is_externally_managed());

        // glm-acp-agent documents an empty result and configures out of band.
        let glm = catalog("glm-acp-agent", vec![agent_method("z-ai-api-key")], false);
        assert!(!glm.supports_reauthentication());
        assert!(glm.is_externally_managed());

        // Grok and Gemini have one browser method each; their API-key methods
        // fail immediately when the variable is unset, so they stay external on
        // their own.
        for (agent, method) in [
            ("grok", "xai.api_key"),
            ("gemini", "gemini-api-key"),
            ("gemini", "vertex-ai"),
            ("gemini", "gateway"),
            ("cursor", "cursor_api_key"),
            ("codex", "api-key"),
        ] {
            let method = agent_method(method);
            assert!(
                !method.is_client_drivable(&AgentId::parse(agent).unwrap(), false),
                "{agent}/{method:?} does not start a sign-in but was called drivable"
            );
        }
    }

    /// An Agent that advertises ACP `logout` owns a credential store it can
    /// rewrite, which makes its `Agent` methods drivable without any per-Agent
    /// evidence — Codex is the reference case.
    #[test]
    fn advertised_logout_makes_agent_methods_drivable() {
        let codex = catalog("codex", vec![agent_method("chat-gpt")], true);
        assert!(codex.supports_reauthentication());
        assert!(!codex.is_externally_managed());
    }

    /// A terminal method is always drivable: the client attaches to the PTY the
    /// authority opened, whatever the logout capability says.
    #[test]
    fn terminal_methods_are_drivable_and_environment_methods_are_not() {
        let terminal = AgentAuthMethod {
            kind: AgentAuthMethodKind::Terminal,
            ..agent_method("vibex-cli-login")
        };
        let catalog = catalog("kiro", vec![terminal.clone()], false);
        assert!(catalog.supports_reauthentication());
        assert!(terminal.is_visible());
        assert!(terminal.is_client_drivable(&AgentId::parse("kiro").unwrap(), false));

        let environment = AgentAuthMethod {
            kind: AgentAuthMethodKind::Environment,
            effect: AgentAuthMethodEffect::RequiresProviderProfile,
            ..agent_method("shared-profile")
        };
        assert!(!environment.is_visible());
        assert!(!environment.is_client_drivable(&AgentId::parse("kiro").unwrap(), true));
    }

    /// The verified table and the drivability rule cannot drift: every pair the
    /// table lists must be Agent-kind (a terminal change would make the entry a
    /// lie) and must resolve to a real catalog Agent.
    #[test]
    fn verified_browser_pairs_name_real_agents_and_agent_kind_methods() {
        let agents = crate::acp_agent_catalog_entries()
            .iter()
            .map(|entry| entry.id)
            .collect::<std::collections::BTreeSet<_>>();
        for (agent, method) in crate::ACP_AGENT_HOST_BROWSER_LOGIN_METHODS {
            assert!(
                agents.contains(agent),
                "{agent} has a verified browser method but is not a catalog Agent"
            );
            assert!(!method.is_empty(), "{agent} lists an empty method id");
            assert!(
                crate::acp_agent_method_opens_host_browser(agent, method),
                "{agent}/{method} was listed but does not resolve"
            );
        }
        assert!(!crate::acp_agent_method_opens_host_browser(
            "grok",
            "xai.api_key"
        ));
    }

    #[test]
    fn browser_handoff_and_client_handles_browser_default_for_older_payloads() {
        let operation_id = AgentAuthenticationOperationId::new();
        let auth_context_id = AgentAuthContextId::new();
        let req_json = serde_json::json!({
            "operationId": operation_id.as_str(),
            "authContextId": auth_context_id.as_str(),
            "expectedContextRevision": 1,
            "methodId": "oauth"
        });
        let req: AgentAuthContextAuthenticateRequest =
            serde_json::from_value(req_json).expect("deserialize authenticate request");
        assert!(!req.client_handles_browser);

        let op_json = serde_json::json!({
            "operationId": operation_id.as_str(),
            "authContextId": auth_context_id.as_str(),
            "expectedContextRevision": 1,
            "methodId": "oauth",
            "state": "authenticating",
            "errorCode": null,
            "createdAtMs": 1,
            "updatedAtMs": 2
        });
        let op: AgentAuthenticationOperation =
            serde_json::from_value(op_json).expect("deserialize operation");
        assert!(op.browser_handoff.is_none());
    }

    #[test]
    fn extracts_oauth_urls_from_ansi_wrapped_pty_and_osc8_output() {
        let wrapped = "\x1b[32mOpen this URL in your browser:\x1b[0m\r\n\
            https://accounts.google.com/o/oauth2/v2/auth?client_id=antigravity-client&response_type=code&redirect_uri=http\r\n\
            %3A%2F%2F127.0.0.1%3A43210%2Foauth2callback&scope=openid%20email&state=AbCdEf12345_xyz\r\n\
            Waiting for callback...\r\n";
        let extracted = extract_oauth_urls_from_text(wrapped);
        assert_eq!(
            extracted,
            vec![
                "https://accounts.google.com/o/oauth2/v2/auth?client_id=antigravity-client&response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A43210%2Foauth2callback&scope=openid%20email&state=AbCdEf12345_xyz"
            ]
        );
        let parsed = Url::parse(&extracted[0]).unwrap();
        assert_eq!(
            extract_loopback_callback_target(&parsed),
            Some((43210, Some("/oauth2callback".to_string())))
        );

        let osc8 = "\x1b]8;;https://auth.openai.com/oauth/authorize?client_id=app_1&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&response_type=code\x07Sign in\x1b]8;;\x07";
        assert_eq!(
            extract_oauth_urls_from_text(osc8),
            vec![
                "https://auth.openai.com/oauth/authorize?client_id=app_1&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&response_type=code"
            ]
        );
    }

    #[test]
    fn filters_out_static_docs_and_api_key_links_while_keeping_oauth_and_device_flows() {
        let output = "\
            Docs: https://docs.anthropic.com/en/docs/claude-code\n\
            API Keys: https://platform.openai.com/api-keys\n\
            Issues: https://github.com/openai/codex/issues/123\n\
            Device login: https://github.com/login/device\n\
            Claude login: https://claude.ai/oauth/authorize?client_id=abc&response_type=code&redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback.\n";
        let extracted = extract_oauth_urls_from_text(output);
        assert_eq!(
            extracted,
            vec![
                "https://github.com/login/device",
                "https://claude.ai/oauth/authorize?client_id=abc&response_type=code&redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback"
            ]
        );
    }
}
