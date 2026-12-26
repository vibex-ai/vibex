//! Zero-process Tier 0 local native credential & account metadata reader.
//!
//! Reads only local host configuration/auth files and the captured
//! [`HostShellEnvSnapshot`] — spawning **zero** child processes and making
//! **zero** OS keychain calls (avoiding macOS Keychain permission popups on
//! startup).
//!
//! Security invariant: raw tokens, API keys, refresh tokens, and JWT strings
//! are inspected in memory strictly for presence or non-secret payload claims
//! (such as email, plan tier, and expiration timestamp) and are **never**
//! stored, returned, persisted, or logged.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::Value;
use url::Url;
use vibex_core::{AgentAccountKind, AgentId, unix_timestamp_ms};
use vibex_db::AgentAuthContextMetadataUpdate;

use crate::shell_env::HostShellEnvSnapshot;

const MAX_LOCAL_ACCOUNT_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Non-secret result of Tier 0 local credential discovery for one Agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalAgentAccountDetection {
    /// `true` when Tier 0 found positive, non-expired evidence of local
    /// authentication (subscription login, API key, gateway, or cloud auth)
    /// sufficient to fast-path promote an `Unverified` context.
    pub authenticated: bool,
    /// `true` when credentials may exist in opaque/keychain storage that Tier 0
    /// intentionally avoids querying synchronously.
    pub pending_background_check: bool,
    pub account_kind: Option<AgentAccountKind>,
    pub plan_label: Option<String>,
    pub plan_tier: Option<String>,
    pub account_email: Option<String>,
    pub account_hint: Option<String>,
    pub sign_in_expires_at_ms: Option<i64>,
    pub authenticated_via_method: Option<String>,
}

impl LocalAgentAccountDetection {
    pub fn to_metadata_update(&self) -> AgentAuthContextMetadataUpdate {
        let computed_hint = self.account_hint.clone().or_else(|| {
            match (
                self.account_email.as_deref(),
                self.plan_label.as_deref().or(self.plan_tier.as_deref()),
            ) {
                (Some(email), Some(plan)) => Some(format!("{email} · {plan}")),
                (Some(email), None) => Some(email.to_string()),
                (None, Some(plan)) => Some(plan.to_string()),
                (None, None) => None,
            }
        });
        AgentAuthContextMetadataUpdate {
            account_hint: computed_hint,
            account_kind: self.account_kind,
            plan_label: self.plan_label.clone(),
            plan_tier: self.plan_tier.clone(),
            account_email: self.account_email.clone(),
            sign_in_expires_at_ms: self.sign_in_expires_at_ms,
            clear_sign_in_expires_at: self.authenticated && self.sign_in_expires_at_ms.is_none(),
            authenticated_via_method: self.authenticated_via_method.clone(),
        }
    }
}

/// Resolves the current user's home directory across Unix and Windows without
/// invoking external commands.
pub fn resolve_user_home(host_env: &HostShellEnvSnapshot) -> Option<PathBuf> {
    host_env
        .get("HOME")
        .or_else(|| host_env.get("USERPROFILE"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
}

/// Runs zero-process Tier 0 local credential discovery for `agent_id`.
pub fn detect_local_agent_account(
    agent_id: &AgentId,
    home: &Path,
    host_env: &HostShellEnvSnapshot,
) -> LocalAgentAccountDetection {
    match agent_id.as_str() {
        "claude" => detect_claude(home, host_env),
        "codex" => detect_codex(home, host_env),
        "gemini" => detect_gemini(home, host_env),
        "opencode" => detect_opencode(home, host_env),
        "copilot" => detect_copilot(home, host_env),
        "kimi" => detect_kimi(home, host_env),
        "cursor" => detect_cursor(home, host_env),
        "qwen" | "qwen-code" => detect_qwen(home, host_env),
        "grok" => detect_grok(home, host_env),
        "devin" => detect_devin(home, host_env),
        "codebuddy-code" => detect_codebuddy(home, host_env),
        "antigravity" => detect_antigravity(home, host_env),
        "pi" => detect_pi(home, host_env),
        "zcode" => detect_zcode(home, host_env),
        "deepseek-harness" => detect_deepseek_harness(home, host_env),
        "hermes" => detect_hermes(home, host_env),
        "cline" => detect_cline(home, host_env),
        "kiro" => detect_local_files_or_env(
            home,
            host_env,
            "Kiro Account",
            &[
                ".kiro/credentials.json",
                ".kiro/auth.json",
                ".aws/credentials",
            ],
            &["AWS_ACCESS_KEY_ID", "AWS_PROFILE"],
        ),
        "trae" => detect_local_files_or_env(
            home,
            host_env,
            "TRAE Account",
            &[".trae/auth.json", ".trae/credentials.json"],
            &["TRAE_API_KEY"],
        ),
        "qoder" => detect_local_files_or_env(
            home,
            host_env,
            "Qoder Account",
            &[".qoder/auth.json", ".qoder/credentials.json"],
            &["QODER_API_KEY"],
        ),
        "qoder-cn" => detect_local_files_or_env(
            home,
            host_env,
            "Qoder CN Account",
            &[".qoder-cn/auth.json", ".qoder-cn/credentials.json"],
            &["QODER_API_KEY"],
        ),
        "goose" => detect_local_files_or_env(
            home,
            host_env,
            "goose Config",
            &[".config/goose/config.yaml", ".goose/config.yaml"],
            &["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GOOGLE_API_KEY"],
        ),
        "mistral-vibe" => detect_local_files_or_env(
            home,
            host_env,
            "Mistral Vibe",
            &[".vibe/config.toml"],
            &["MISTRAL_API_KEY"],
        ),
        "auggie" => detect_local_files_or_env(
            home,
            host_env,
            "Augment Account",
            &[".augment/session.json"],
            &["AUGMENT_SESSION_AUTH", "AUGMENT_API_TOKEN"],
        ),
        "amp-acp" => detect_local_files_or_env(
            home,
            host_env,
            "Amp Account",
            &[".local/share/amp/secrets.json"],
            &["AMP_API_KEY"],
        ),
        "factory-droid" => detect_local_files_or_env(
            home,
            host_env,
            "Factory Account",
            &[".factory/auth.json", ".factory/settings.json"],
            &["FACTORY_API_KEY"],
        ),
        "junie" => detect_local_files_or_env(
            home,
            host_env,
            "Junie Account",
            &[".junie/auth.json"],
            &["JUNIE_API_KEY"],
        ),
        "kilo" => detect_local_files_or_env(
            home,
            host_env,
            "Kilo Account",
            &[".config/kilo/auth.json", ".kilo/auth.json"],
            &["KILOCODE_API_KEY", "OPENAI_API_KEY"],
        ),
        "glm-acp-agent" => detect_local_files_or_env(
            home,
            host_env,
            "GLM API Key",
            &[],
            &["Z_AI_API_KEY", "ZHIPU_API_KEY"],
        ),
        "codewhale" => detect_local_files_or_env(
            home,
            host_env,
            "CodeWhale",
            &[".codewhale/auth.json", ".codewhale/config.toml"],
            &["CODEWHALE_API_KEY", "OPENAI_API_KEY"],
        ),
        "poolside" => detect_local_files_or_env(
            home,
            host_env,
            "Poolside",
            &[".poolside/auth.json"],
            &["POOLSIDE_API_KEY"],
        ),
        "gitlab-duo" => detect_local_files_or_env(
            home,
            host_env,
            "GitLab Duo",
            &[
                ".config/gitlab-duo/auth.json",
                ".config/glab-cli/config.yml",
            ],
            &["GITLAB_TOKEN"],
        ),
        "muse-code" => detect_local_files_or_env(
            home,
            host_env,
            "Meta Muse Code",
            &[".config/muse/auth.json"],
            &["META_API_KEY"],
        ),
        "minimax-code" => detect_local_files_or_env(
            home,
            host_env,
            "MiniMax Code",
            &[".minimax/auth.json", ".minimax/config.json"],
            &["MINIMAX_API_KEY"],
        ),
        "bob" => detect_local_files_or_env(
            home,
            host_env,
            "IBM Bob",
            &[".bob/auth.json"],
            &["BOB_API_KEY", "IBM_BOB_API_KEY"],
        ),
        "cortex-code" => detect_local_files_or_env(
            home,
            host_env,
            "Snowflake Cortex",
            &[".snowflake/connections.toml", ".snowflake/config.toml"],
            &["SNOWFLAKE_ACCOUNT"],
        ),
        "omp" => detect_local_files_or_env(
            home,
            host_env,
            "OMP",
            &[".config/omp/auth.json", ".omp/auth.json"],
            &["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY"],
        ),
        "kimchi" => detect_local_files_or_env(
            home,
            host_env,
            "Kimchi",
            &[".config/kimchi/harness/auth.json"],
            &["OPENAI_API_KEY", "ANTHROPIC_API_KEY"],
        ),
        "openhands" => detect_local_files_or_env(
            home,
            host_env,
            "OpenHands",
            &[".openhands/config.toml", ".openhands/settings.json"],
            &["LLM_API_KEY"],
        ),
        "blackbox" => detect_local_files_or_env(
            home,
            host_env,
            "Blackbox AI",
            &[".blackbox/config.json", ".blackbox-cli-v2/config.json"],
            &["BLACKBOX_API_KEY"],
        ),
        "openclaw" => detect_local_files_or_env(
            home,
            host_env,
            "OpenClaw",
            &[".config/openclaw/openclaw.json", ".openclaw/openclaw.json"],
            &["OPENCLAW_API_KEY"],
        ),
        "crush" => detect_local_files_or_env(
            home,
            host_env,
            "Crush",
            &[".config/crush/crush.json"],
            &["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "ZAI_API_KEY"],
        ),
        "aider" => detect_local_files_or_env(
            home,
            host_env,
            "Aider",
            &[".aider.conf.yml"],
            &["OPENAI_API_KEY", "ANTHROPIC_API_KEY"],
        ),
        "fast-agent" => detect_local_files_or_env(
            home,
            host_env,
            "fast-agent",
            &[],
            &["GENERIC_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"],
        ),
        "jcode" => detect_local_files_or_env(
            home,
            host_env,
            "Jcode Account",
            &[
                ".jcode/auth.json",
                ".jcode/openai-auth.json",
                ".config/jcode/jcode-subscription.env",
                ".config/jcode/anthropic.env",
                ".config/jcode/openai.env",
                ".config/jcode/openrouter.env",
                ".config/jcode/openai-compatible.env",
                ".config/jcode/gemini.env",
                ".config/jcode/deepseek.env",
            ],
            &[
                "ANTHROPIC_API_KEY",
                "OPENAI_API_KEY",
                "OPENROUTER_API_KEY",
                "GEMINI_API_KEY",
            ],
        ),
        "sigit" | "cagent" | "command-code" | "autodev" | "stakpak" | "vtcode" | "crow-cli"
        | "dirac" | "dimcode" | "deepagents" | "minion-code" | "nova" | "autohand" | "harn" => {
            detect_local_files_or_env(
                home,
                host_env,
                "API Key",
                &[],
                &["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "OPENROUTER_API_KEY"],
            )
        }
        _ => LocalAgentAccountDetection {
            pending_background_check: true,
            ..Default::default()
        },
    }
}

/// Lightweight zero-process detector for catalog Agents whose local
/// credentials live in standard config files or API key environment variables.
fn detect_local_files_or_env(
    home: &Path,
    host_env: &HostShellEnvSnapshot,
    label: &str,
    relative_files: &[&str],
    env_keys: &[&str],
) -> LocalAgentAccountDetection {
    for rel in relative_files {
        let path = home.join(rel);
        if path.is_file()
            && fs::metadata(&path)
                .map(|meta| meta.len() > 2)
                .unwrap_or(false)
        {
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some(label.to_string()),
                authenticated_via_method: Some("local_config_file".to_string()),
                ..Default::default()
            };
        }
    }
    for key in env_keys {
        if non_empty_env(host_env, key).is_some() {
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::ApiKey),
                plan_label: Some(format!("{label} ({key})")),
                authenticated_via_method: Some("local_api_key_env".to_string()),
                ..Default::default()
            };
        }
    }
    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_claude(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let config_dir = env_dir(host_env, "CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"));
    let settings = read_json_file(&config_dir.join("settings.json"));
    let settings_local = read_json_file(&config_dir.join("settings.local.json"));

    let setting_env = |key: &str| -> Option<String> {
        settings_local
            .as_ref()
            .and_then(|v| json_env_string(v, key))
            .or_else(|| settings.as_ref().and_then(|v| json_env_string(v, key)))
            .or_else(|| non_empty_env(host_env, key))
    };

    if is_truthy_opt(setting_env("CLAUDE_CODE_USE_BEDROCK").as_deref()) {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ExternalCloud),
            plan_label: Some("Amazon Bedrock".to_string()),
            plan_tier: Some("bedrock".to_string()),
            authenticated_via_method: Some("local_cloud_env".to_string()),
            ..Default::default()
        };
    }
    if is_truthy_opt(setting_env("CLAUDE_CODE_USE_VERTEX").as_deref()) {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ExternalCloud),
            plan_label: Some("Google Vertex AI".to_string()),
            plan_tier: Some("vertex".to_string()),
            authenticated_via_method: Some("local_cloud_env".to_string()),
            ..Default::default()
        };
    }

    let base_url = setting_env("ANTHROPIC_BASE_URL");
    let has_api_key = setting_env("ANTHROPIC_API_KEY").is_some();
    let has_auth_token = setting_env("ANTHROPIC_AUTH_TOKEN").is_some();
    if has_api_key || has_auth_token {
        if let Some(url) = base_url.as_deref()
            && !is_default_anthropic_url(url)
        {
            let host = extract_host_label(url);
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::Gateway),
                plan_label: Some("Custom Gateway".to_string()),
                account_hint: host.map(|h| format!("Gateway ({h})")),
                authenticated_via_method: Some("local_gateway_env".to_string()),
                ..Default::default()
            };
        }
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Anthropic API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }

    // Check `~/.claude.json` and `<CLAUDE_CONFIG_DIR>/.claude.json` for OAuth account metadata.
    let claude_json = read_json_file(&config_dir.join(".claude.json"))
        .or_else(|| read_json_file(&home.join(".claude.json")));
    let credentials_json = read_json_file(&config_dir.join(".credentials.json"));
    let has_oauth_env = setting_env("CLAUDE_CODE_OAUTH_TOKEN").is_some();

    let mut email: Option<String> = None;
    let mut raw_tier: Option<String> = None;
    let mut expires_at_ms: Option<i64> = None;
    let mut has_oauth_record = has_oauth_env;

    if let Some(doc) = claude_json.as_ref()
        && let Some(oauth_account) = doc.get("oauthAccount").and_then(Value::as_object)
    {
        email = oauth_account
            .get("emailAddress")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        raw_tier = oauth_account
            .get("subscriptionType")
            .or_else(|| oauth_account.get("billingType"))
            .or_else(|| oauth_account.get("rateLimitTier"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        if email.is_some()
            || oauth_account
                .get("accountUuid")
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty())
        {
            has_oauth_record = true;
        }
    }

    if let Some(creds) = credentials_json.as_ref()
        && let Some(oauth) = creds.get("claudeAiOauth").and_then(Value::as_object)
    {
        let has_refresh = oauth
            .get("refreshToken")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        let has_token = has_refresh
            || oauth
                .get("accessToken")
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty());
        if has_token {
            has_oauth_record = true;
        }
        if raw_tier.is_none() {
            raw_tier = oauth
                .get("subscriptionType")
                .or_else(|| oauth.get("rateLimitTier"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToOwned::to_owned);
        }
        // Only treat `expiresAt` as a hard sign-in expiry when no refresh
        // token is present to silently renew the short-lived access token.
        expires_at_ms = (!has_refresh)
            .then(|| oauth.get("expiresAt").and_then(parse_timestamp_ms))
            .flatten();
    }

    if has_oauth_record {
        let (plan_label, plan_tier) = normalize_claude_plan(raw_tier.as_deref());
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some(plan_label),
            plan_tier,
            account_email: email,
            sign_in_expires_at_ms: expires_at_ms,
            authenticated_via_method: Some("local_oauth".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_codex(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let codex_home = env_dir(host_env, "CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
    let auth_json = read_json_file(&codex_home.join("auth.json"));
    let config_toml = read_text_file(&codex_home.join("config.toml"));
    let custom_model_provider = config_toml
        .as_deref()
        .and_then(|raw| extract_toml_section_string_key(raw, None, "model_provider"))
        .filter(|provider| !provider.eq_ignore_ascii_case("openai"));
    let provider_section = custom_model_provider
        .as_deref()
        .map(|provider| format!("model_providers.{provider}"));
    let custom_base_url = provider_section
        .as_deref()
        .and_then(|section| {
            config_toml
                .as_deref()
                .and_then(|raw| extract_toml_section_string_key(raw, Some(section), "base_url"))
        })
        .or_else(|| non_empty_env(host_env, "OPENAI_BASE_URL"))
        .or_else(|| {
            config_toml
                .as_deref()
                .and_then(|raw| extract_toml_section_string_key(raw, None, "base_url"))
        });

    if let Some(doc) = auth_json.as_ref() {
        let auth_mode = doc
            .get("auth_mode")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase());
        let tokens = doc.get("tokens").and_then(Value::as_object);
        let id_token = tokens
            .and_then(|t| t.get("id_token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let has_refresh_token = tokens
            .and_then(|t| t.get("refresh_token"))
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        let has_oauth_token = id_token.is_some()
            || has_refresh_token
            || tokens
                .and_then(|t| t.get("access_token"))
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty());

        let prefers_api_key = auth_mode.as_deref() == Some("apikey")
            || auth_mode.as_deref() == Some("api_key")
            || custom_model_provider.is_some();

        if has_oauth_token && !prefers_api_key {
            let claims = id_token.and_then(decode_jwt_payload_claims);
            let email = claims.as_ref().and_then(|c| c.email.clone());
            let raw_plan = claims.as_ref().and_then(|c| c.plan_type.clone());
            // When `tokens.refresh_token` is present, Codex / `codex-acp` can
            // silently refresh short-lived `id_token` / `access_token` JWTs
            // without forcing the user to sign in again. Only expose JWT `exp`
            // as a hard sign-in expiry for non-refreshable credentials.
            let expires_at_ms = (!has_refresh_token)
                .then(|| claims.as_ref().and_then(|c| c.expires_at_ms))
                .flatten();
            let (plan_label, plan_tier) = normalize_codex_plan(raw_plan.as_deref());
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some(plan_label),
                plan_tier,
                account_email: email,
                sign_in_expires_at_ms: expires_at_ms,
                authenticated_via_method: Some("local_chatgpt_oauth".to_string()),
                ..Default::default()
            };
        }

        let file_api_key = doc
            .get("OPENAI_API_KEY")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        if file_api_key {
            return build_codex_api_detection(
                custom_model_provider.as_deref(),
                custom_base_url.as_deref(),
            );
        }
    }

    let provider_has_credentials = provider_section
        .as_deref()
        .zip(config_toml.as_deref())
        .is_some_and(|(section, raw)| {
            toml_section_has_non_empty_key(raw, section, "experimental_bearer_token")
                || toml_section_has_non_empty_key(raw, section, "http_headers")
                || extract_toml_section_string_key(raw, Some(section), "env_key")
                    .is_some_and(|env_key| host_env.has_non_empty(&env_key))
        });

    if provider_has_credentials
        || host_env.has_non_empty("OPENAI_API_KEY")
        || host_env.has_non_empty("CODEX_API_KEY")
    {
        return build_codex_api_detection(
            custom_model_provider.as_deref(),
            custom_base_url.as_deref(),
        );
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn build_codex_api_detection(
    custom_model_provider: Option<&str>,
    custom_base_url: Option<&str>,
) -> LocalAgentAccountDetection {
    let is_gateway = custom_model_provider.is_some()
        || custom_base_url.is_some_and(|url| !is_default_openai_url(url));
    if is_gateway {
        let label = custom_model_provider
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "Custom Gateway".to_string());
        let hint = custom_base_url
            .and_then(extract_host_label)
            .map(|host| format!("{label} ({host})"))
            .or_else(|| Some(label.clone()));
        LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Gateway),
            plan_label: Some(label),
            account_hint: hint,
            authenticated_via_method: Some("local_gateway_env".to_string()),
            ..Default::default()
        }
    } else {
        LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("OpenAI API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        }
    }
}

fn detect_gemini(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    if is_truthy_opt(host_env.get("GOOGLE_GENAI_USE_VERTEXAI"))
        || (host_env.has_non_empty("GOOGLE_CLOUD_PROJECT")
            && host_env.has_non_empty("GOOGLE_APPLICATION_CREDENTIALS"))
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ExternalCloud),
            plan_label: Some("Google Vertex AI".to_string()),
            plan_tier: Some("vertex".to_string()),
            authenticated_via_method: Some("local_cloud_env".to_string()),
            ..Default::default()
        };
    }

    if host_env.has_non_empty("GEMINI_API_KEY") || host_env.has_non_empty("GOOGLE_API_KEY") {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Gemini API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }

    let gemini_dir = home.join(".gemini");
    let accounts_json = read_json_file(&gemini_dir.join("google_accounts.json"));
    let oauth_json = read_json_file(&gemini_dir.join("oauth_creds.json"));
    let settings_json = read_json_file(&gemini_dir.join("settings.json"));

    let mut email = accounts_json
        .as_ref()
        .and_then(|v| v.get("active"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let mut expires_at_ms = None;
    let mut has_oauth = false;

    if let Some(oauth) = oauth_json.as_ref().and_then(Value::as_object) {
        let has_refresh = oauth
            .get("refresh_token")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        let has_access = oauth
            .get("access_token")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        let raw_expiry_ms = oauth.get("expiry_date").and_then(parse_timestamp_ms);
        let access_not_expired = raw_expiry_ms.is_none_or(|exp| exp > unix_timestamp_ms());
        if has_refresh || (has_access && access_not_expired) {
            has_oauth = true;
        }
        // Only treat `expiry_date` as a hard sign-in expiry when no refresh
        // token is present to silently renew the short-lived access token.
        expires_at_ms = (!has_refresh).then_some(raw_expiry_ms).flatten();
        if email.is_none()
            && let Some(id_token) = oauth.get("id_token").and_then(Value::as_str)
            && let Some(claims) = decode_jwt_payload_claims(id_token)
        {
            email = claims.email;
        }
    }

    let selected_auth = settings_json.as_ref().and_then(|v| {
        v.pointer("/security/auth/selectedType")
            .or_else(|| v.get("selectedAuthType"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });

    if has_oauth || (email.is_some() && selected_auth.is_some()) {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some("Google Account".to_string()),
            account_email: email,
            sign_in_expires_at_ms: expires_at_ms,
            authenticated_via_method: Some("local_google_oauth".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_opencode(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let auth_candidates = opencode_auth_paths(home, host_env);
    for path in auth_candidates {
        let Some(Value::Object(map)) = read_json_file(&path) else {
            continue;
        };
        let mut providers: Vec<String> = Vec::new();
        let mut has_oauth = false;
        let mut has_api = false;
        for (provider_id, entry) in &map {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let entry_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
            let valid = match entry_type {
                "oauth" => {
                    let ok = obj
                        .get("access")
                        .or_else(|| obj.get("refresh"))
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty());
                    if ok {
                        has_oauth = true;
                    }
                    ok
                }
                "api" => {
                    let ok = obj
                        .get("key")
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty());
                    if ok {
                        has_api = true;
                    }
                    ok
                }
                _ => obj
                    .get("key")
                    .or_else(|| obj.get("access"))
                    .or_else(|| obj.get("token"))
                    .and_then(Value::as_str)
                    .is_some_and(|v| !v.trim().is_empty()),
            };
            if valid {
                providers.push(provider_id.clone());
            }
        }
        if !providers.is_empty() {
            providers.sort();
            let preview = if providers.len() <= 2 {
                providers.join(", ")
            } else {
                format!("{}, +{}", providers[..2].join(", "), providers.len() - 2)
            };
            let kind = if has_oauth {
                AgentAccountKind::Subscription
            } else if has_api {
                AgentAccountKind::ApiKey
            } else {
                AgentAccountKind::Unknown
            };
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(kind),
                plan_label: Some(format!("OpenCode ({preview})")),
                authenticated_via_method: Some("local_opencode_auth".to_string()),
                ..Default::default()
            };
        }
    }

    // Fallback: check if user configured OpenCode config + standard API key env.
    let config_exists = opencode_config_paths(home, host_env)
        .into_iter()
        .any(|path| path.is_file());
    if config_exists
        && (host_env.has_non_empty("OPENROUTER_API_KEY")
            || host_env.has_non_empty("ANTHROPIC_API_KEY")
            || host_env.has_non_empty("OPENAI_API_KEY"))
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("OpenCode API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_copilot(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    if host_env.has_non_empty("GH_TOKEN")
        || host_env.has_non_empty("GITHUB_TOKEN")
        || host_env.has_non_empty("COPILOT_GITHUB_TOKEN")
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some("GitHub Copilot".to_string()),
            authenticated_via_method: Some("local_github_token".to_string()),
            ..Default::default()
        };
    }

    let gh_hosts_candidates = [
        env_dir(host_env, "GH_CONFIG_DIR").map(|d| d.join("hosts.yml")),
        env_dir(host_env, "XDG_CONFIG_HOME").map(|d| d.join("gh").join("hosts.yml")),
        Some(home.join(".config").join("gh").join("hosts.yml")),
        env_dir(host_env, "APPDATA").map(|d| d.join("GitHub CLI").join("hosts.yml")),
    ];
    for path in gh_hosts_candidates.into_iter().flatten() {
        if let Some(content) = read_text_file(&path)
            && content.contains("github.com")
        {
            let user = extract_yaml_simple_value(&content, "user");
            if user.is_some() || content.contains("oauth_token:") {
                return LocalAgentAccountDetection {
                    authenticated: true,
                    account_kind: Some(AgentAccountKind::Subscription),
                    plan_label: Some("GitHub Copilot".to_string()),
                    account_hint: user.map(|u| format!("@{u} · GitHub Copilot")),
                    authenticated_via_method: Some("local_gh_hosts".to_string()),
                    ..Default::default()
                };
            }
        }
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_kimi(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    if host_env.has_non_empty("KIMI_API_KEY") || host_env.has_non_empty("MOONSHOT_API_KEY") {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Kimi API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }
    let kimi_home = env_dir(host_env, "KIMI_CODE_HOME")
        .or_else(|| env_dir(host_env, "KIMI_HOME"))
        .unwrap_or_else(|| home.join(".kimi"));
    for path in [
        kimi_home.join("credentials").join("kimi-code.json"),
        kimi_home.join("credentials.json"),
    ] {
        if let Some(creds) = read_json_file(&path)
            && let Some(obj) = creds.as_object()
            && obj
                .get("access_token")
                .or_else(|| obj.get("refresh_token"))
                .or_else(|| obj.get("api_key"))
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty())
        {
            let email = json_non_empty_str(
                obj.get("email")
                    .or_else(|| obj.get("user").and_then(|u| u.get("email"))),
            );
            let username = json_non_empty_str(obj.get("username"));
            let plan_label = json_non_empty_str(obj.get("plan").or_else(|| obj.get("tier")))
                .map(|plan| capitalize_ascii(&plan))
                .unwrap_or_else(|| "Kimi Code".to_string());
            let account_hint = email
                .as_deref()
                .or(username.as_deref())
                .map(|acct| format!("{acct} · {plan_label}"));
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some(plan_label),
                account_email: email,
                account_hint,
                authenticated_via_method: Some("local_oauth".to_string()),
                ..Default::default()
            };
        }
    }
    if let Some(config) = read_text_file(&kimi_home.join("config.toml"))
        && extract_toml_string_key(&config, "api_key").is_some()
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Kimi API".to_string()),
            authenticated_via_method: Some("local_config".to_string()),
            ..Default::default()
        };
    }
    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_cursor(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    if host_env.has_non_empty("CURSOR_API_KEY") {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Cursor API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }
    if let Some(doc) = read_json_file(&home.join(".cursor").join("auth.json"))
        && let Some(obj) = doc.as_object()
        && obj
            .get("accessToken")
            .or_else(|| obj.get("token"))
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty())
    {
        let email = obj
            .get("email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some("Cursor".to_string()),
            account_email: email,
            authenticated_via_method: Some("local_oauth".to_string()),
            ..Default::default()
        };
    }
    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_qwen(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    if host_env.has_non_empty("DASHSCOPE_API_KEY") {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("DashScope API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }
    if let Some(oauth) = read_json_file(&home.join(".qwen").join("oauth_creds.json"))
        && let Some(obj) = oauth.as_object()
        && obj
            .get("access_token")
            .or_else(|| obj.get("refresh_token"))
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty())
    {
        let has_refresh = obj
            .get("refresh_token")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty());
        let expires_at_ms = (!has_refresh)
            .then(|| obj.get("expiry_date").and_then(parse_timestamp_ms))
            .flatten();
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some("Qwen Account".to_string()),
            sign_in_expires_at_ms: expires_at_ms,
            authenticated_via_method: Some("local_oauth".to_string()),
            ..Default::default()
        };
    }
    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_grok(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    if host_env.has_non_empty("XAI_API_KEY") || host_env.has_non_empty("GROK_API_KEY") {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("xAI API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }
    if let Some(cfg) = read_json_file(&home.join(".grok").join("user-settings.json"))
        .or_else(|| read_json_file(&home.join(".grok").join("config.json")))
        && cfg
            .get("apiKey")
            .or_else(|| cfg.get("api_key"))
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty())
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("xAI API".to_string()),
            authenticated_via_method: Some("local_config".to_string()),
            ..Default::default()
        };
    }
    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_devin(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let env_detection = detect_env_api_key(host_env, &["DEVIN_API_KEY"], "Devin API");
    if env_detection.authenticated {
        return env_detection;
    }

    let xdg_config = env_dir(host_env, "XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    for candidate in [
        home.join(".devin").join("auth.json"),
        home.join(".devin").join("config.json"),
        xdg_config.join("devin").join("auth.json"),
        xdg_config.join("devin").join("config.json"),
    ] {
        if let Some(val) = read_json_file(&candidate)
            && let Some(obj) = val.as_object()
        {
            let email = json_non_empty_str(obj.get("email"));
            let user_or_org = email
                .clone()
                .or_else(|| json_non_empty_str(obj.get("user")))
                .or_else(|| json_non_empty_str(obj.get("org")));
            let has_token = obj
                .get("access_token")
                .or_else(|| obj.get("token"))
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty());
            if has_token || user_or_org.is_some() {
                let plan_label = json_non_empty_str(obj.get("plan").or_else(|| obj.get("tier")))
                    .map(|p| capitalize_ascii(&p))
                    .unwrap_or_else(|| "Devin Account".to_string());
                let account_hint = user_or_org.map(|u| format!("{u} · {plan_label}"));
                return LocalAgentAccountDetection {
                    authenticated: true,
                    account_kind: Some(AgentAccountKind::Subscription),
                    plan_label: Some(plan_label),
                    account_email: email,
                    account_hint,
                    authenticated_via_method: Some("local_devin_auth".to_string()),
                    ..Default::default()
                };
            }
        }
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_codebuddy(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let env_detection = detect_env_api_key(
        host_env,
        &["CODEBUDDY_API_KEY", "TENCENT_CODEBUDDY_API_KEY"],
        "CodeBuddy API",
    );
    if env_detection.authenticated {
        return env_detection;
    }

    let dir = home.join(".codebuddy");
    let mut email = None;
    let mut account_label = None;
    let mut plan_label = None;

    if let Some(user_state) = read_json_file(&dir.join("user-state.json")) {
        email = json_non_empty_str(user_state.get("email"));
        account_label = email.clone().or_else(|| {
            json_non_empty_str(
                user_state
                    .get("username")
                    .or_else(|| user_state.get("userName"))
                    .or_else(|| user_state.get("uid")),
            )
        });
        plan_label = json_non_empty_str(
            user_state
                .get("plan")
                .or_else(|| user_state.get("tier"))
                .or_else(|| user_state.get("subscription")),
        )
        .map(|p| capitalize_ascii(&p));
    }

    if account_label.is_none() || plan_label.is_none() {
        let storage_dir = dir.join("local_storage");
        if fs::symlink_metadata(&storage_dir).is_ok_and(|meta| meta.file_type().is_dir())
            && let Ok(entries) = fs::read_dir(&storage_dir)
        {
            for entry in entries.flatten().take(12) {
                if !entry
                    .file_type()
                    .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
                {
                    continue;
                }
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Some(val) = read_json_file(&path) else {
                    continue;
                };
                if email.is_none() {
                    email = json_non_empty_str(val.get("email"));
                }
                if account_label.is_none() {
                    account_label = email.clone().or_else(|| {
                        json_non_empty_str(
                            val.get("nickName")
                                .or_else(|| val.get("userName"))
                                .or_else(|| val.get("username")),
                        )
                    });
                }
                if plan_label.is_none() {
                    plan_label = json_non_empty_str(val.get("plan").or_else(|| val.get("vipType")))
                        .map(|p| capitalize_ascii(&p));
                }
                if account_label.is_some() && plan_label.is_some() {
                    break;
                }
            }
        }
    }

    if account_label.is_some() || plan_label.is_some() {
        let plan = plan_label.unwrap_or_else(|| "CodeBuddy Account".to_string());
        let account_hint = account_label.map(|label| format!("{label} · {plan}"));
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some(plan),
            account_email: email,
            account_hint,
            authenticated_via_method: Some("local_codebuddy_state".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_antigravity(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let google_active_email = read_json_file(&home.join(".gemini").join("google_accounts.json"))
        .and_then(|doc| json_non_empty_str(doc.get("active")));

    // 1. Antigravity ACP server credentials (`~/.gemini/antigravity-acp/*`).
    let acp_dir = home.join(".gemini").join("antigravity-acp");
    let acp_token = read_json_file(&acp_dir.join("acp_token.json"));
    let acp_business_token = read_json_file(&acp_dir.join("acp_business_token.json"));
    let acp_settings = read_json_file(&acp_dir.join("settings.json"));
    let acp_auth_type = acp_settings
        .as_ref()
        .and_then(|v| v.get("auth"))
        .and_then(|v| json_non_empty_str(v.get("type")));

    if acp_token.is_some()
        || acp_business_token.is_some()
        || matches!(
            acp_auth_type.as_deref(),
            Some("oauth-personal" | "oauth-business")
        )
    {
        let plan_label = match acp_auth_type.as_deref() {
            Some("oauth-business") => "Google Account (Business)".to_string(),
            Some("oauth-personal") => "Google Account".to_string(),
            _ if acp_business_token.is_some() => "Google Account (Business)".to_string(),
            _ => "Google Account".to_string(),
        };
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some(plan_label),
            account_email: google_active_email,
            authenticated_via_method: Some("local_antigravity_acp_oauth".to_string()),
            ..Default::default()
        };
    }

    // 2. Legacy/CLI Antigravity account files.
    if let Some(doc) = read_json_file(&home.join(".gemini").join("antigravity").join("auth.json"))
        .or_else(|| read_json_file(&home.join(".gemini").join("antigravity_accounts.json")))
        && let Some(obj) = doc.as_object()
        && !obj.is_empty()
    {
        let email = json_non_empty_str(obj.get("email").or_else(|| obj.get("active")))
            .or(google_active_email.clone());
        let has_cred = email.is_some()
            || obj
                .get("access_token")
                .or_else(|| obj.get("refresh_token"))
                .and_then(Value::as_str)
                .is_some_and(|v| !v.trim().is_empty());
        if has_cred {
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some("Google Account".to_string()),
                account_email: email,
                authenticated_via_method: Some("local_oauth".to_string()),
                ..Default::default()
            };
        }
    }

    // 3. Official `agy` CLI credential scope or completed onboarding cache.
    let xdg_config = env_dir(host_env, "XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let has_cli_scope = xdg_config
        .join("antigravity")
        .join("credential-user-scope")
        .is_file()
        || home
            .join(".config")
            .join("antigravity")
            .join("credential-user-scope")
            .is_file();
    let cli_cache_dir = home.join(".gemini").join("antigravity-cli").join("cache");
    let onboarding_complete = read_json_file(&cli_cache_dir.join("onboarding.json"))
        .and_then(|v| v.get("onboardingComplete").and_then(Value::as_bool))
        .unwrap_or(false);
    let has_cli_acp_auth_state = read_json_file(&cli_cache_dir.join("acp-auth-state.json"))
        .and_then(|v| v.as_object().map(|obj| !obj.is_empty()))
        .unwrap_or(false);
    if has_cli_scope || onboarding_complete || has_cli_acp_auth_state {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some("Google Account".to_string()),
            account_email: google_active_email,
            authenticated_via_method: Some("local_antigravity_cli".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_pi(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let pi_dir =
        env_dir(host_env, "PI_CODING_AGENT_DIR").unwrap_or_else(|| home.join(".pi").join("agent"));

    if let Some(doc) = read_json_file(&pi_dir.join("auth.json"))
        && let Some(map) = doc.as_object()
    {
        let mut providers = Vec::new();
        let mut has_oauth = false;
        let mut has_api = false;
        for (provider_id, entry) in map {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let entry_type = obj
                .get("type")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let valid = match entry_type.as_str() {
                "oauth" => {
                    let ok = obj
                        .get("access")
                        .or_else(|| obj.get("refresh"))
                        .or_else(|| obj.get("access_token"))
                        .or_else(|| obj.get("refresh_token"))
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty());
                    if ok {
                        has_oauth = true;
                    }
                    ok
                }
                "api" | "api_key" | "apikey" => {
                    let ok = obj
                        .get("key")
                        .or_else(|| obj.get("apiKey"))
                        .or_else(|| obj.get("api_key"))
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty());
                    if ok {
                        has_api = true;
                    }
                    ok
                }
                _ => {
                    let ok = obj
                        .get("key")
                        .or_else(|| obj.get("apiKey"))
                        .or_else(|| obj.get("access"))
                        .or_else(|| obj.get("token"))
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty());
                    if ok {
                        has_api = true;
                    }
                    ok
                }
            };
            if valid {
                providers.push(provider_id.clone());
            }
        }
        if !providers.is_empty() {
            providers.sort();
            let preview = if providers.len() <= 2 {
                providers.join(", ")
            } else {
                format!("{}, +{}", providers[..2].join(", "), providers.len() - 2)
            };
            let kind = if has_oauth {
                AgentAccountKind::Subscription
            } else if has_api {
                AgentAccountKind::ApiKey
            } else {
                AgentAccountKind::Unknown
            };
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(kind),
                plan_label: Some(format!("Pi ({preview})")),
                authenticated_via_method: Some("local_pi_auth".to_string()),
                ..Default::default()
            };
        }
    }

    if pi_dir.join("settings.json").is_file()
        && [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "OPENROUTER_API_KEY",
            "DEEPSEEK_API_KEY",
            "XAI_API_KEY",
            "GROQ_API_KEY",
            "MISTRAL_API_KEY",
        ]
        .iter()
        .any(|key| host_env.has_non_empty(key))
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Pi API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_zcode(home: &Path, _host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let zcode_dir = home.join(".zcode").join("v2");
    let creds = read_json_file(&zcode_dir.join("credentials.json"));
    let cache = read_json_file(&zcode_dir.join("coding-plan-cache.json"));

    let mut email = None;
    let mut account_label = None;
    let mut plan_label = None;

    if let Some(user_info) = creds.as_ref().and_then(|v| {
        v.get("oauth:bigmodel:user_info")
            .or_else(|| v.get("oauth:zai:user_info"))
    }) {
        let parsed = match user_info {
            Value::String(raw) => serde_json::from_str::<Value>(raw).ok(),
            other => Some(other.clone()),
        };
        if let Some(info) = parsed {
            email = json_non_empty_str(info.get("email"));
            account_label = email.clone().or_else(|| {
                json_non_empty_str(
                    info.get("nickname")
                        .or_else(|| info.get("name"))
                        .or_else(|| info.get("phone")),
                )
            });
            plan_label = json_non_empty_str(info.get("plan").or_else(|| info.get("vipLevel")))
                .map(|p| capitalize_ascii(&p));
        }
    }

    if plan_label.is_none()
        && let Some(items) = cache
            .as_ref()
            .and_then(|v| v.get("entryStatus"))
            .and_then(|v| v.get("items"))
            .and_then(Value::as_array)
    {
        let active_plans: Vec<String> = items
            .iter()
            .filter_map(|item| {
                let status = json_non_empty_str(item.get("status"))?;
                if status.eq_ignore_ascii_case("active")
                    || status.eq_ignore_ascii_case("subscribed")
                    || item.get("active").and_then(Value::as_bool) == Some(true)
                {
                    json_non_empty_str(item.get("name").or_else(|| item.get("provider")))
                } else {
                    None
                }
            })
            .collect();
        if !active_plans.is_empty() {
            plan_label = Some(active_plans.join(" · "));
        }
    }

    let has_token = creds.as_ref().is_some_and(|v| {
        [
            "oauth:bigmodel:access_token",
            "oauth:zai:access_token",
            "zcodejwttoken",
        ]
        .iter()
        .any(|key| {
            v.get(*key)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
    });

    if has_token || account_label.is_some() || plan_label.is_some() {
        let plan = plan_label.unwrap_or_else(|| "ZCode Coding Plan".to_string());
        let account_hint = account_label.map(|label| format!("{label} · {plan}"));
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::Subscription),
            plan_label: Some(plan),
            account_email: email,
            account_hint,
            authenticated_via_method: Some("local_zcode_oauth".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_deepseek_harness(
    home: &Path,
    host_env: &HostShellEnvSnapshot,
) -> LocalAgentAccountDetection {
    if host_env.has_non_empty("DEEPSEEK_API_KEY") {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("DeepSeek API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }

    let dsh_home = env_dir(host_env, "DSH_HOME").unwrap_or_else(|| home.join(".dsh"));
    if let Some(raw) = read_text_file(&dsh_home.join(".credentials.yaml")) {
        let has_key = raw.lines().any(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                return false;
            }
            let Some((key, val)) = trimmed.split_once(':') else {
                return false;
            };
            let k = key.trim().to_ascii_lowercase();
            if k != "api_key" && k != "deepseek_api_key" {
                return false;
            }
            let clean = val
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            !clean.is_empty() && !clean.eq_ignore_ascii_case("null")
        });
        if has_key {
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::ApiKey),
                plan_label: Some("DeepSeek API".to_string()),
                authenticated_via_method: Some("local_dsh_credentials".to_string()),
                ..Default::default()
            };
        }
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_hermes(home: &Path, host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let hermes_dir = env_dir(host_env, "HERMES_HOME").unwrap_or_else(|| home.join(".hermes"));
    if let Some(auth) = read_json_file(&hermes_dir.join("auth.json")) {
        let active_provider =
            json_non_empty_str(auth.get("active_provider")).map(|p| capitalize_ascii(&p));

        if let Some(pool) = auth.get("credential_pool").and_then(Value::as_object) {
            let mut first_label = None;
            let mut total_entries = 0usize;
            for entries in pool.values() {
                if let Some(list) = entries.as_array() {
                    for entry in list {
                        total_entries += 1;
                        if first_label.is_none() {
                            first_label = json_non_empty_str(entry.get("label"));
                        }
                    }
                }
            }
            if total_entries > 0 {
                let plan = active_provider.unwrap_or_else(|| "Hermes".to_string());
                let account_hint = first_label.map(|label| format!("{label} · {plan}"));
                return LocalAgentAccountDetection {
                    authenticated: true,
                    account_kind: Some(AgentAccountKind::Subscription),
                    plan_label: Some(plan),
                    account_hint,
                    authenticated_via_method: Some("local_hermes_auth".to_string()),
                    ..Default::default()
                };
            }
        }

        if let Some(providers) = auth.get("providers").and_then(Value::as_object)
            && !providers.is_empty()
        {
            let mut names: Vec<String> = providers.keys().cloned().collect();
            names.sort();
            let preview = if names.len() <= 2 {
                names.join(", ")
            } else {
                format!("{}, +{}", names[..2].join(", "), names.len() - 2)
            };
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::ApiKey),
                plan_label: Some(active_provider.unwrap_or_else(|| format!("Hermes ({preview})"))),
                authenticated_via_method: Some("local_hermes_auth".to_string()),
                ..Default::default()
            };
        }
    }

    if (hermes_dir.join("config.yaml").is_file() || hermes_dir.join("settings.json").is_file())
        && [
            "OPENROUTER_API_KEY",
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "NOUS_API_KEY",
            "GEMINI_API_KEY",
        ]
        .iter()
        .any(|key| host_env.has_non_empty(key))
    {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some("Hermes API".to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn detect_cline(home: &Path, _host_env: &HostShellEnvSnapshot) -> LocalAgentAccountDetection {
    let data_dir = home.join(".cline").join("data");
    let secrets = read_json_file(&data_dir.join("secrets.json"));
    let global_state = read_json_file(&data_dir.join("globalState.json"));

    let act_provider = global_state
        .as_ref()
        .and_then(|v| json_non_empty_str(v.get("actModeApiProvider")))
        .map(|p| capitalize_ascii(&p));

    if let Some(Value::Object(map)) = secrets {
        let has_cline_account = ["clineAccountId", "cline:clineAccountId", "clineApiKey"]
            .iter()
            .any(|key| {
                map.get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|v| !v.trim().is_empty())
            });
        if has_cline_account {
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::Subscription),
                plan_label: Some("Cline Account".to_string()),
                authenticated_via_method: Some("local_cline_account".to_string()),
                ..Default::default()
            };
        }

        let mut key_providers: Vec<String> = map
            .iter()
            .filter(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            .map(|(k, _)| k.trim_end_matches("ApiKey").to_string())
            .filter(|k| !k.is_empty())
            .collect();
        if !key_providers.is_empty() {
            key_providers.sort();
            let preview = if key_providers.len() <= 2 {
                key_providers.join(", ")
            } else {
                format!(
                    "{}, +{}",
                    key_providers[..2].join(", "),
                    key_providers.len() - 2
                )
            };
            return LocalAgentAccountDetection {
                authenticated: true,
                account_kind: Some(AgentAccountKind::ApiKey),
                plan_label: Some(act_provider.unwrap_or_else(|| format!("Cline ({preview})"))),
                authenticated_via_method: Some("local_api_key".to_string()),
                ..Default::default()
            };
        }
    }

    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn json_non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn detect_env_api_key(
    host_env: &HostShellEnvSnapshot,
    keys: &[&str],
    label: &str,
) -> LocalAgentAccountDetection {
    if keys.iter().any(|key| host_env.has_non_empty(key)) {
        return LocalAgentAccountDetection {
            authenticated: true,
            account_kind: Some(AgentAccountKind::ApiKey),
            plan_label: Some(label.to_string()),
            authenticated_via_method: Some("local_api_key".to_string()),
            ..Default::default()
        };
    }
    LocalAgentAccountDetection {
        pending_background_check: true,
        ..Default::default()
    }
}

fn opencode_auth_paths(home: &Path, host_env: &HostShellEnvSnapshot) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(xdg) = env_dir(host_env, "XDG_DATA_HOME") {
        paths.push(xdg.join("opencode").join("auth.json"));
    }
    paths.push(
        home.join(".local")
            .join("share")
            .join("opencode")
            .join("auth.json"),
    );
    if let Some(appdata) = env_dir(host_env, "APPDATA") {
        paths.push(appdata.join("opencode").join("auth.json"));
    }
    if let Some(local_appdata) = env_dir(host_env, "LOCALAPPDATA") {
        paths.push(local_appdata.join("opencode").join("auth.json"));
    }
    paths
}

fn opencode_config_paths(home: &Path, host_env: &HostShellEnvSnapshot) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(xdg) = env_dir(host_env, "XDG_CONFIG_HOME") {
        paths.push(xdg.join("opencode").join("opencode.json"));
    }
    paths.push(home.join(".config").join("opencode").join("opencode.json"));
    if let Some(appdata) = env_dir(host_env, "APPDATA") {
        paths.push(appdata.join("opencode").join("opencode.json"));
    }
    paths
}

#[derive(Debug, Default)]
struct JwtAccountClaims {
    email: Option<String>,
    plan_type: Option<String>,
    expires_at_ms: Option<i64>,
}

/// Decodes ONLY the non-secret JSON payload segment of a JWT using base64url.
/// Never performs signature verification and never returns or retains the token.
fn decode_jwt_payload_claims(jwt: &str) -> Option<JwtAccountClaims> {
    let mut parts = jwt.trim().split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?;
    if payload_b64.is_empty() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_b64))
        .ok()?;
    let json: Value = serde_json::from_slice(&decoded).ok()?;
    let auth_ns = json
        .get("https://api.openai.com/auth")
        .and_then(Value::as_object);
    let profile_ns = json
        .get("https://api.openai.com/profile")
        .and_then(Value::as_object);

    let email = json
        .get("email")
        .or_else(|| profile_ns.and_then(|ns| ns.get("email")))
        .or_else(|| auth_ns.and_then(|ns| ns.get("email")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let plan_type = auth_ns
        .and_then(|ns| ns.get("chatgpt_plan_type"))
        .or_else(|| json.get("chatgpt_plan_type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let expires_at_ms = json
        .get("exp")
        .and_then(Value::as_i64)
        .filter(|exp| *exp > 0)
        .map(|exp_secs| exp_secs.saturating_mul(1000));

    Some(JwtAccountClaims {
        email,
        plan_type,
        expires_at_ms,
    })
}

fn normalize_claude_plan(raw: Option<&str>) -> (String, Option<String>) {
    let Some(raw) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return ("Claude Account".to_string(), None);
    };
    let lower = raw.to_ascii_lowercase();
    if lower.contains("max") {
        ("Claude Max".to_string(), Some("max".to_string()))
    } else if lower.contains("pro") {
        ("Claude Pro".to_string(), Some("pro".to_string()))
    } else if lower.contains("team") {
        ("Claude Team".to_string(), Some("team".to_string()))
    } else if lower.contains("enterprise") {
        (
            "Claude Enterprise".to_string(),
            Some("enterprise".to_string()),
        )
    } else if lower.contains("free") {
        ("Claude Free".to_string(), Some("free".to_string()))
    } else {
        ("Claude Account".to_string(), Some(lower))
    }
}

fn normalize_codex_plan(raw: Option<&str>) -> (String, Option<String>) {
    let Some(raw) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return ("ChatGPT Account".to_string(), None);
    };
    let lower = raw.to_ascii_lowercase();
    let label = match lower.as_str() {
        "plus" => "ChatGPT Plus".to_string(),
        "pro" => "ChatGPT Pro".to_string(),
        "team" => "ChatGPT Team".to_string(),
        "enterprise" => "ChatGPT Enterprise".to_string(),
        "edu" => "ChatGPT Edu".to_string(),
        "go" => "ChatGPT Go".to_string(),
        "free" => "ChatGPT Free".to_string(),
        _ => format!("ChatGPT {}", capitalize_ascii(&lower)),
    };
    (label, Some(lower))
}

fn capitalize_ascii(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn read_text_file(path: &Path) -> Option<String> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        let lstat = fs::symlink_metadata(path).ok()?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return None;
        }
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_LOCAL_ACCOUNT_FILE_BYTES {
        return None;
    }
    let initial_cap = usize::try_from(meta.len().min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    file.take(MAX_LOCAL_ACCOUNT_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_LOCAL_ACCOUNT_FILE_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn read_json_file(path: &Path) -> Option<Value> {
    let raw = read_text_file(path)?;
    serde_json::from_str(&raw).ok()
}

fn json_env_string(doc: &Value, key: &str) -> Option<String> {
    doc.get("env")
        .and_then(|env| env.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn non_empty_env(host_env: &HostShellEnvSnapshot, key: &str) -> Option<String> {
    host_env
        .get(key)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn env_dir(host_env: &HostShellEnvSnapshot, key: &str) -> Option<PathBuf> {
    non_empty_env(host_env, key).map(PathBuf::from)
}

fn is_truthy_opt(value: Option<&str>) -> bool {
    value.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

fn parse_timestamp_ms(value: &Value) -> Option<i64> {
    let raw = value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|v| i64::try_from(v).ok()))?;
    if raw <= 0 {
        return None;
    }
    // Distinguish seconds (10 digits) from milliseconds (13 digits).
    if raw < 10_000_000_000 {
        Some(raw.saturating_mul(1000))
    } else {
        Some(raw)
    }
}

fn is_default_anthropic_url(raw: &str) -> bool {
    Url::parse(raw.trim())
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| host == "api.anthropic.com")
}

fn is_default_openai_url(raw: &str) -> bool {
    Url::parse(raw.trim())
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| host == "api.openai.com")
}

fn extract_host_label(raw: &str) -> Option<String> {
    Url::parse(raw.trim())
        .ok()
        .and_then(|url| url.host_str().map(ToOwned::to_owned))
}

fn extract_toml_string_key(content: &str, key: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let value = rhs.trim();
        let unquoted = unquote_toml_string(value);
        if !unquoted.is_empty() {
            return Some(unquoted.to_string());
        }
    }
    None
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_string(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
        .trim()
}

fn normalize_toml_section_header(line: &str) -> Option<String> {
    let inner = line
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
        .or_else(|| line.strip_prefix('[').and_then(|s| s.strip_suffix(']')))?
        .trim();
    if inner.is_empty() {
        return None;
    }
    let normalized = inner
        .split('.')
        .map(|segment| unquote_toml_string(segment.trim()))
        .collect::<Vec<_>>()
        .join(".");
    Some(normalized)
}

fn extract_toml_section_string_key(
    content: &str,
    target_section: Option<&str>,
    key: &str,
) -> Option<String> {
    let mut current_section: Option<String> = None;
    for raw_line in content.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            current_section = normalize_toml_section_header(line);
            continue;
        }
        if current_section.as_deref() != target_section {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let unquoted = unquote_toml_string(rhs.trim());
        if !unquoted.is_empty() {
            return Some(unquoted.to_string());
        }
    }
    None
}

fn toml_section_has_non_empty_key(content: &str, target_section: &str, key: &str) -> bool {
    let subtable = format!("{target_section}.{key}");
    let mut current_section: Option<String> = None;
    for raw_line in content.lines() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            current_section = normalize_toml_section_header(line);
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let value = rhs.trim();
        if current_section.as_deref() == Some(subtable.as_str()) {
            if !unquote_toml_string(value).is_empty() {
                return true;
            }
            continue;
        }
        if current_section.as_deref() != Some(target_section) || lhs.trim() != key {
            continue;
        }
        if let Some(inline_table) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            if !inline_table.trim().is_empty() {
                return true;
            }
        } else if !unquote_toml_string(value).is_empty() {
            return true;
        }
    }
    false
}

fn extract_yaml_simple_value(content: &str, key: &str) -> Option<String> {
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            continue;
        };
        if lhs.trim() != key {
            continue;
        }
        let value = rhs.trim().trim_matches('"').trim_matches('\'').trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use vibex_core::ShellEnvSource;

    use super::*;

    fn env_with(pairs: &[(&str, &str)]) -> HostShellEnvSnapshot {
        HostShellEnvSnapshot {
            source: ShellEnvSource::LoginShell,
            search_paths: Vec::new(),
            vars: pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    fn fake_jwt(payload_json: &str) -> String {
        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"alg":"RS256","typ":"JWT"}"#);
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload_json);
        format!("{header}.{payload}.signature")
    }

    #[test]
    fn claude_detects_oauth_subscription_gateway_and_bedrock() {
        let home = tempfile::tempdir().unwrap();
        let claude = AgentId::parse("claude").unwrap();

        // Empty home -> not authenticated, pending background check
        let empty = detect_local_agent_account(&claude, home.path(), &env_with(&[]));
        assert!(!empty.authenticated);
        assert!(empty.pending_background_check);

        // OAuth account in ~/.claude.json
        fs::write(
            home.path().join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"dev@example.com","subscriptionType":"max_20x"}}"#,
        )
        .unwrap();
        let oauth = detect_local_agent_account(&claude, home.path(), &env_with(&[]));
        assert!(oauth.authenticated);
        assert_eq!(oauth.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(oauth.account_email.as_deref(), Some("dev@example.com"));
        assert_eq!(oauth.plan_label.as_deref(), Some("Claude Max"));
        assert_eq!(oauth.plan_tier.as_deref(), Some("max"));

        // Gateway via settings.json env overrides OAuth
        fs::create_dir_all(home.path().join(".claude")).unwrap();
        fs::write(
            home.path().join(".claude").join("settings.json"),
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://llm.corp.internal","ANTHROPIC_AUTH_TOKEN":"tok-redacted"}}"#,
        )
        .unwrap();
        let gateway = detect_local_agent_account(&claude, home.path(), &env_with(&[]));
        assert!(gateway.authenticated);
        assert_eq!(gateway.account_kind, Some(AgentAccountKind::Gateway));
        assert_eq!(
            gateway.account_hint.as_deref(),
            Some("Gateway (llm.corp.internal)")
        );
        // Never leak raw secret token
        assert!(!format!("{gateway:?}").contains("tok-redacted"));

        // Bedrock env
        let bedrock = detect_local_agent_account(
            &claude,
            home.path(),
            &env_with(&[("CLAUDE_CODE_USE_BEDROCK", "1")]),
        );
        assert!(bedrock.authenticated);
        assert_eq!(bedrock.account_kind, Some(AgentAccountKind::ExternalCloud));
        assert_eq!(bedrock.plan_label.as_deref(), Some("Amazon Bedrock"));
    }

    #[test]
    fn codex_decodes_chatgpt_jwt_claims_and_distinguishes_gateway() {
        let home = tempfile::tempdir().unwrap();
        let codex = AgentId::parse("codex").unwrap();
        let codex_dir = home.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();

        let jwt = fake_jwt(
            r#"{"email":"codex@example.com","exp":1893456000,"https://api.openai.com/auth":{"chatgpt_plan_type":"pro"}}"#,
        );
        fs::write(
            codex_dir.join("auth.json"),
            format!(r#"{{"auth_mode":"chatgpt","tokens":{{"id_token":"{jwt}"}}}}"#),
        )
        .unwrap();

        let sub = detect_local_agent_account(&codex, home.path(), &env_with(&[]));
        assert!(sub.authenticated);
        assert_eq!(sub.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(sub.account_email.as_deref(), Some("codex@example.com"));
        assert_eq!(sub.plan_label.as_deref(), Some("ChatGPT Pro"));
        assert_eq!(sub.plan_tier.as_deref(), Some("pro"));
        assert_eq!(sub.sign_in_expires_at_ms, Some(1_893_456_000_000));
        assert!(!format!("{sub:?}").contains(&jwt));

        // Custom model_provider + API key -> Gateway
        fs::write(
            codex_dir.join("config.toml"),
            "model_provider = \"corp_proxy\"\nbase_url = \"https://openai.corp.example/v1\"\n",
        )
        .unwrap();
        fs::write(
            codex_dir.join("auth.json"),
            r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-secret-never-logged"}"#,
        )
        .unwrap();
        let gw = detect_local_agent_account(&codex, home.path(), &env_with(&[]));
        assert!(gw.authenticated);
        assert_eq!(gw.account_kind, Some(AgentAccountKind::Gateway));
        assert_eq!(gw.plan_label.as_deref(), Some("corp_proxy"));
        assert!(!format!("{gw:?}").contains("sk-secret-never-logged"));
    }

    #[test]
    fn codex_selects_active_model_provider_section_and_provider_credentials() {
        let home = tempfile::tempdir().unwrap();
        let codex = AgentId::parse("codex").unwrap();
        let codex_dir = home.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();

        // No auth.json, multiple [model_providers.*] tables; active provider
        // is `magpie` with experimental_bearer_token.
        fs::write(
            codex_dir.join("config.toml"),
            r#"
model_provider = "magpie"
model_catalog_json = "magpie-models.json"

[model_providers.other]
base_url = "https://wrong.example.com/v1"

[model_providers.magpie]
base_url = "https://magpie.internal:8443/v1"
experimental_bearer_token = "tok-super-secret"
"#,
        )
        .unwrap();

        let detected = detect_local_agent_account(&codex, home.path(), &env_with(&[]));
        assert!(detected.authenticated);
        assert_eq!(detected.account_kind, Some(AgentAccountKind::Gateway));
        assert_eq!(detected.plan_label.as_deref(), Some("magpie"));
        assert_eq!(
            detected.account_hint.as_deref(),
            Some("magpie (magpie.internal)")
        );
        assert!(!format!("{detected:?}").contains("tok-super-secret"));

        // Active provider authenticating via env_key in host shell env.
        fs::write(
            codex_dir.join("config.toml"),
            r#"
model_provider = "corp"

[model_providers.other]
base_url = "https://wrong.example.com/v1"

[model_providers.corp]
base_url = "https://corp.gateway.local/v1"
env_key = "CORP_GATEWAY_TOKEN"
"#,
        )
        .unwrap();
        let unauthed = detect_local_agent_account(&codex, home.path(), &env_with(&[]));
        assert!(!unauthed.authenticated);

        let authed = detect_local_agent_account(
            &codex,
            home.path(),
            &env_with(&[("CORP_GATEWAY_TOKEN", "secret-token")]),
        );
        assert!(authed.authenticated);
        assert_eq!(authed.account_kind, Some(AgentAccountKind::Gateway));
        assert_eq!(authed.plan_label.as_deref(), Some("corp"));
        assert_eq!(
            authed.account_hint.as_deref(),
            Some("corp (corp.gateway.local)")
        );
    }

    #[test]
    fn gemini_and_opencode_detect_local_credentials() {
        let home = tempfile::tempdir().unwrap();
        let gemini = AgentId::parse("gemini").unwrap();
        let gemini_dir = home.path().join(".gemini");
        fs::create_dir_all(&gemini_dir).unwrap();
        fs::write(
            gemini_dir.join("google_accounts.json"),
            r#"{"active":"guser@gmail.com"}"#,
        )
        .unwrap();
        fs::write(
            gemini_dir.join("oauth_creds.json"),
            r#"{"refresh_token":"rt-secret","expiry_date":1900000000000}"#,
        )
        .unwrap();
        let g = detect_local_agent_account(&gemini, home.path(), &env_with(&[]));
        assert!(g.authenticated);
        assert_eq!(g.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(g.account_email.as_deref(), Some("guser@gmail.com"));
        assert!(!format!("{g:?}").contains("rt-secret"));

        let opencode = AgentId::parse("opencode").unwrap();
        let oc_dir = home.path().join(".local").join("share").join("opencode");
        fs::create_dir_all(&oc_dir).unwrap();
        fs::write(
            oc_dir.join("auth.json"),
            r#"{"anthropic":{"type":"oauth","access":"oa-secret"},"openai":{"type":"api","key":"sk-secret"}}"#,
        )
        .unwrap();
        let oc = detect_local_agent_account(&opencode, home.path(), &env_with(&[]));
        assert!(oc.authenticated);
        assert_eq!(oc.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(
            oc.plan_label.as_deref(),
            Some("OpenCode (anthropic, openai)")
        );
        assert!(!format!("{oc:?}").contains("oa-secret"));
        assert!(!format!("{oc:?}").contains("sk-secret"));
    }

    #[test]
    fn pi_zcode_and_deepseek_harness_detect_local_credentials() {
        let home = tempfile::tempdir().unwrap();

        // Pi (`PI_CODING_AGENT_DIR` override & multi-provider auth.json)
        let pi = AgentId::parse("pi").unwrap();
        let custom_pi = home.path().join("custom-pi");
        fs::create_dir_all(&custom_pi).unwrap();
        fs::write(
            custom_pi.join("auth.json"),
            r#"{"anthropic":{"type":"oauth","access":"pi-oa-secret"},"deepseek":{"type":"api","key":"pi-sk-secret"}}"#,
        )
        .unwrap();
        let pi_env = env_with(&[("PI_CODING_AGENT_DIR", custom_pi.to_str().unwrap())]);
        let pi_det = detect_local_agent_account(&pi, home.path(), &pi_env);
        assert!(pi_det.authenticated);
        assert_eq!(pi_det.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(
            pi_det.plan_label.as_deref(),
            Some("Pi (anthropic, deepseek)")
        );
        assert!(!format!("{pi_det:?}").contains("pi-oa-secret"));
        assert!(!format!("{pi_det:?}").contains("pi-sk-secret"));

        // ZCode (`~/.zcode/v2/credentials.json` + `coding-plan-cache.json`)
        let zcode = AgentId::parse("zcode").unwrap();
        let zcode_dir = home.path().join(".zcode").join("v2");
        fs::create_dir_all(&zcode_dir).unwrap();
        fs::write(
            zcode_dir.join("credentials.json"),
            r#"{"oauth:bigmodel:access_token":"zcode-tok-secret","oauth:bigmodel:user_info":"{\"email\":\"z@example.com\",\"plan\":\"pro\"}"}"#,
        )
        .unwrap();
        let zc_det = detect_local_agent_account(&zcode, home.path(), &env_with(&[]));
        assert!(zc_det.authenticated);
        assert_eq!(zc_det.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(zc_det.account_email.as_deref(), Some("z@example.com"));
        assert_eq!(zc_det.plan_label.as_deref(), Some("Pro"));
        assert!(!format!("{zc_det:?}").contains("zcode-tok-secret"));

        // DeepSeek Harness (`DSH_HOME/.credentials.yaml` and env var)
        let dsh = AgentId::parse("deepseek-harness").unwrap();
        let dsh_dir = home.path().join("dsh-home");
        fs::create_dir_all(&dsh_dir).unwrap();
        fs::write(
            dsh_dir.join(".credentials.yaml"),
            "# local credentials\ndeepseek_api_key: \"dsh-sk-secret\"\n",
        )
        .unwrap();
        let dsh_env = env_with(&[("DSH_HOME", dsh_dir.to_str().unwrap())]);
        let dsh_det = detect_local_agent_account(&dsh, home.path(), &dsh_env);
        assert!(dsh_det.authenticated);
        assert_eq!(dsh_det.account_kind, Some(AgentAccountKind::ApiKey));
        assert_eq!(dsh_det.plan_label.as_deref(), Some("DeepSeek API"));
        assert!(!format!("{dsh_det:?}").contains("dsh-sk-secret"));
    }

    #[test]
    fn hermes_cline_kimi_antigravity_devin_codebuddy_and_qwen_code_detect_local_credentials() {
        let home = tempfile::tempdir().unwrap();

        // Hermes (`~/.hermes/auth.json` credential_pool)
        let hermes = AgentId::parse("hermes").unwrap();
        let hermes_dir = home.path().join(".hermes");
        fs::create_dir_all(&hermes_dir).unwrap();
        fs::write(
            hermes_dir.join("auth.json"),
            r#"{"active_provider":"nous","credential_pool":{"nous":[{"label":"primary","token":"hermes-secret"}]}}"#,
        )
        .unwrap();
        let h_det = detect_local_agent_account(&hermes, home.path(), &env_with(&[]));
        assert!(h_det.authenticated);
        assert_eq!(h_det.account_kind, Some(AgentAccountKind::Subscription));
        assert_eq!(h_det.plan_label.as_deref(), Some("Nous"));
        assert!(!format!("{h_det:?}").contains("hermes-secret"));

        // Cline (`~/.cline/data/secrets.json` + `globalState.json`)
        let cline = AgentId::parse("cline").unwrap();
        let cline_dir = home.path().join(".cline").join("data");
        fs::create_dir_all(&cline_dir).unwrap();
        fs::write(
            cline_dir.join("globalState.json"),
            r#"{"actModeApiProvider":"anthropic"}"#,
        )
        .unwrap();
        fs::write(
            cline_dir.join("secrets.json"),
            r#"{"apiKey":"cline-sk-secret"}"#,
        )
        .unwrap();
        let c_det = detect_local_agent_account(&cline, home.path(), &env_with(&[]));
        assert!(c_det.authenticated);
        assert_eq!(c_det.account_kind, Some(AgentAccountKind::ApiKey));
        assert_eq!(c_det.plan_label.as_deref(), Some("Anthropic"));
        assert!(!format!("{c_det:?}").contains("cline-sk-secret"));

        // Kimi (`~/.kimi/credentials/kimi-code.json`)
        let kimi = AgentId::parse("kimi").unwrap();
        let kimi_creds = home.path().join(".kimi").join("credentials");
        fs::create_dir_all(&kimi_creds).unwrap();
        fs::write(
            kimi_creds.join("kimi-code.json"),
            r#"{"access_token":"kimi-secret","email":"kimi@example.com","tier":"pro"}"#,
        )
        .unwrap();
        let k_det = detect_local_agent_account(&kimi, home.path(), &env_with(&[]));
        assert!(k_det.authenticated);
        assert_eq!(k_det.account_email.as_deref(), Some("kimi@example.com"));
        assert_eq!(k_det.plan_label.as_deref(), Some("Pro"));
        assert!(!format!("{k_det:?}").contains("kimi-secret"));

        // Antigravity (`~/.gemini/antigravity-acp/acp_token.json`)
        let agy = AgentId::parse("antigravity").unwrap();
        let agy_dir = home.path().join(".gemini").join("antigravity-acp");
        fs::create_dir_all(&agy_dir).unwrap();
        fs::write(
            home.path().join(".gemini").join("google_accounts.json"),
            r#"{"active":"agy@gmail.com"}"#,
        )
        .unwrap();
        fs::write(
            agy_dir.join("acp_token.json"),
            r#"{"project_id":"demo","access_token":"agy-secret"}"#,
        )
        .unwrap();
        let agy_det = detect_local_agent_account(&agy, home.path(), &env_with(&[]));
        assert!(agy_det.authenticated);
        assert_eq!(agy_det.account_email.as_deref(), Some("agy@gmail.com"));
        assert!(!format!("{agy_det:?}").contains("agy-secret"));

        // Devin (`~/.devin/auth.json`)
        let devin = AgentId::parse("devin").unwrap();
        let devin_dir = home.path().join(".devin");
        fs::create_dir_all(&devin_dir).unwrap();
        fs::write(
            devin_dir.join("auth.json"),
            r#"{"email":"devin@example.com","access_token":"devin-secret","plan":"team"}"#,
        )
        .unwrap();
        let d_det = detect_local_agent_account(&devin, home.path(), &env_with(&[]));
        assert!(d_det.authenticated);
        assert_eq!(d_det.account_email.as_deref(), Some("devin@example.com"));
        assert_eq!(d_det.plan_label.as_deref(), Some("Team"));
        assert!(!format!("{d_det:?}").contains("devin-secret"));

        // CodeBuddy (`~/.codebuddy/user-state.json`)
        let cb = AgentId::parse("codebuddy-code").unwrap();
        let cb_dir = home.path().join(".codebuddy");
        fs::create_dir_all(&cb_dir).unwrap();
        fs::write(
            cb_dir.join("user-state.json"),
            r#"{"email":"cb@example.com","plan":"pro"}"#,
        )
        .unwrap();
        let cb_det = detect_local_agent_account(&cb, home.path(), &env_with(&[]));
        assert!(cb_det.authenticated);
        assert_eq!(cb_det.account_email.as_deref(), Some("cb@example.com"));
        assert_eq!(cb_det.plan_label.as_deref(), Some("Pro"));

        // Qwen Code (`qwen-code` id alias)
        let qwen = AgentId::parse("qwen-code").unwrap();
        let q_det = detect_local_agent_account(
            &qwen,
            home.path(),
            &env_with(&[("DASHSCOPE_API_KEY", "qwen-secret")]),
        );
        assert!(q_det.authenticated);
        assert_eq!(q_det.plan_label.as_deref(), Some("DashScope API"));
        assert!(!format!("{q_det:?}").contains("qwen-secret"));
    }

    #[test]
    fn refreshable_oauth_credentials_omit_short_lived_expiry_across_agents() {
        let home = tempfile::tempdir().unwrap();

        // 1. Codex ChatGPT OAuth with refresh_token omits short-lived id_token exp.
        let codex = AgentId::parse("codex").unwrap();
        let codex_dir = home.path().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        let jwt = fake_jwt(
            r#"{"email":"codex@example.com","exp":1700010000,"https://api.openai.com/auth":{"chatgpt_plan_type":"plus"}}"#,
        );
        fs::write(
            codex_dir.join("auth.json"),
            format!(
                r#"{{"auth_mode":"chatgpt","tokens":{{"id_token":"{jwt}","refresh_token":"rt-codex-secret"}}}}"#
            ),
        )
        .unwrap();
        let codex_refreshable = detect_local_agent_account(&codex, home.path(), &env_with(&[]));
        assert!(codex_refreshable.authenticated);
        assert_eq!(
            codex_refreshable.account_email.as_deref(),
            Some("codex@example.com")
        );
        assert_eq!(
            codex_refreshable.plan_label.as_deref(),
            Some("ChatGPT Plus")
        );
        assert_eq!(codex_refreshable.sign_in_expires_at_ms, None);
        assert!(
            codex_refreshable
                .to_metadata_update()
                .clear_sign_in_expires_at
        );
        assert!(!format!("{codex_refreshable:?}").contains("rt-codex-secret"));

        // Blank refresh_token is NOT refreshable and keeps the JWT expiry.
        fs::write(
            codex_dir.join("auth.json"),
            format!(
                r#"{{"auth_mode":"chatgpt","tokens":{{"id_token":"{jwt}","refresh_token":"   "}}}}"#
            ),
        )
        .unwrap();
        let codex_non_refreshable = detect_local_agent_account(&codex, home.path(), &env_with(&[]));
        assert!(codex_non_refreshable.authenticated);
        assert_eq!(
            codex_non_refreshable.sign_in_expires_at_ms,
            Some(1_700_010_000_000)
        );
        assert!(
            !codex_non_refreshable
                .to_metadata_update()
                .clear_sign_in_expires_at
        );

        // 2. Claude OAuth with refreshToken omits short-lived expiresAt.
        let claude = AgentId::parse("claude").unwrap();
        let claude_dir = home.path().join(".claude");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::write(
            claude_dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"at-secret","refreshToken":"rt-claude-secret","expiresAt":1700010000000,"subscriptionType":"pro"}}"#,
        )
        .unwrap();
        let claude_refreshable = detect_local_agent_account(&claude, home.path(), &env_with(&[]));
        assert!(claude_refreshable.authenticated);
        assert_eq!(claude_refreshable.sign_in_expires_at_ms, None);
        assert!(!format!("{claude_refreshable:?}").contains("rt-claude-secret"));

        fs::write(
            claude_dir.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"at-secret","expiresAt":1700010000000,"subscriptionType":"pro"}}"#,
        )
        .unwrap();
        let claude_non_refreshable =
            detect_local_agent_account(&claude, home.path(), &env_with(&[]));
        assert!(claude_non_refreshable.authenticated);
        assert_eq!(
            claude_non_refreshable.sign_in_expires_at_ms,
            Some(1_700_010_000_000)
        );

        // 3. Gemini OAuth with refresh_token omits expired expiry_date.
        let gemini = AgentId::parse("gemini").unwrap();
        let gemini_dir = home.path().join(".gemini");
        fs::create_dir_all(&gemini_dir).unwrap();
        fs::write(
            gemini_dir.join("oauth_creds.json"),
            r#"{"access_token":"at-secret","refresh_token":"rt-gemini-secret","expiry_date":1700010000000}"#,
        )
        .unwrap();
        let gemini_refreshable = detect_local_agent_account(&gemini, home.path(), &env_with(&[]));
        assert!(gemini_refreshable.authenticated);
        assert_eq!(gemini_refreshable.sign_in_expires_at_ms, None);
        assert!(!format!("{gemini_refreshable:?}").contains("rt-gemini-secret"));

        // 4. Qwen OAuth with refresh_token omits expiry_date; without refresh_token preserves it.
        let qwen = AgentId::parse("qwen").unwrap();
        let qwen_dir = home.path().join(".qwen");
        fs::create_dir_all(&qwen_dir).unwrap();
        fs::write(
            qwen_dir.join("oauth_creds.json"),
            r#"{"access_token":"at-secret","refresh_token":"rt-qwen-secret","expiry_date":1700010000000}"#,
        )
        .unwrap();
        let qwen_refreshable = detect_local_agent_account(&qwen, home.path(), &env_with(&[]));
        assert!(qwen_refreshable.authenticated);
        assert_eq!(qwen_refreshable.sign_in_expires_at_ms, None);
        assert!(!format!("{qwen_refreshable:?}").contains("rt-qwen-secret"));

        fs::write(
            qwen_dir.join("oauth_creds.json"),
            r#"{"access_token":"at-secret","expiry_date":1700010000000}"#,
        )
        .unwrap();
        let qwen_non_refreshable = detect_local_agent_account(&qwen, home.path(), &env_with(&[]));
        assert!(qwen_non_refreshable.authenticated);
        assert_eq!(
            qwen_non_refreshable.sign_in_expires_at_ms,
            Some(1_700_010_000_000)
        );
    }

    #[test]
    fn local_account_readers_reject_oversized_files_and_symlinks() {
        let home = tempfile::tempdir().unwrap();

        let valid = home.path().join("valid.json");
        fs::write(&valid, r#"{"email":"ok@example.com"}"#).unwrap();
        assert_eq!(
            read_json_file(&valid)
                .and_then(|v| v.get("email").and_then(Value::as_str).map(str::to_owned)),
            Some("ok@example.com".to_string())
        );

        // Oversized (> 4 MiB) credential file is ignored cleanly.
        let oversized = home.path().join("huge.json");
        fs::write(
            &oversized,
            vec![b' '; (MAX_LOCAL_ACCOUNT_FILE_BYTES as usize) + 1],
        )
        .unwrap();
        assert!(read_text_file(&oversized).is_none());
        assert!(read_json_file(&oversized).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            // Symlinked auth.json and config.toml are ignored.
            let outside = tempfile::tempdir().unwrap();
            let outside_secret = outside.path().join("secret.json");
            fs::write(
                &outside_secret,
                r#"{"email":"leaked@example.com","plan":"pro"}"#,
            )
            .unwrap();
            let outside_toml = outside.path().join("config.toml");
            fs::write(&outside_toml, "api_key = \"sk-secret\"\n").unwrap();

            let kimi_dir = home.path().join(".kimi");
            fs::create_dir_all(&kimi_dir).unwrap();
            symlink(&outside_toml, kimi_dir.join("config.toml")).unwrap();
            let kimi = AgentId::parse("kimi").unwrap();
            let kimi_det = detect_local_agent_account(&kimi, home.path(), &env_with(&[]));
            assert!(
                !kimi_det.authenticated,
                "symlinked ~/.kimi/config.toml must be ignored"
            );

            // Symlinked CodeBuddy local_storage JSON entry is skipped.
            let cb_storage = home.path().join(".codebuddy").join("local_storage");
            fs::create_dir_all(&cb_storage).unwrap();
            symlink(&outside_secret, cb_storage.join("linked.json")).unwrap();
            let cb = AgentId::parse("codebuddy-code").unwrap();
            let cb_det = detect_local_agent_account(&cb, home.path(), &env_with(&[]));
            assert!(
                !cb_det.authenticated,
                "symlinked CodeBuddy local_storage json must be skipped"
            );
        }
    }
}
