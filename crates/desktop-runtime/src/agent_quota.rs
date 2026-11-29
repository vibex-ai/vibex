//! Native subscription account and quota collectors for supported Agents.
//!
//! Each user-visible Agent stores its native credentials and exposes quota
//! telemetry differently (OAuth usage APIs, credit balance endpoints, CLI
//! commands, local session telemetry, or local account config). This service
//! adapts to each Agent individually, caches results briefly in memory, never
//! logs or returns secret credentials, and falls back honestly to local state
//! when live quota telemetry is unavailable.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::process::Command;
use vibex_core::{
    AgentId, AgentQuotaBalance, AgentQuotaDetailItem, AgentQuotaStatus, AgentQuotaWindow,
    AgentQuotaWindowKind, AgentSubscriptionQuota, AgentSubscriptionQuotaList,
    USER_VISIBLE_AGENT_IDS, builtin_agent_definitions, unix_timestamp_ms,
};

const CACHE_TTL_MS: i64 = 60_000;
const HTTP_TIMEOUT: Duration = Duration::from_secs(6);
const CLI_TIMEOUT: Duration = Duration::from_secs(4);
const ANTIGRAVITY_CLI_TIMEOUT: Duration = Duration::from_secs(15);
const USER_AGENT: &str = "Vibex-Desktop/0.1";

#[derive(Debug, Clone)]
struct CachedQuota {
    snapshot: AgentSubscriptionQuota,
    cached_at_ms: i64,
}

#[derive(Clone, Default)]
pub struct AgentSubscriptionQuotaService {
    cache: Arc<Mutex<HashMap<String, CachedQuota>>>,
}

impl AgentSubscriptionQuotaService {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get_agent_quota(
        &self,
        agent_id: &AgentId,
        force_refresh: bool,
    ) -> AgentSubscriptionQuota {
        let now_ms = unix_timestamp_ms();
        if !force_refresh
            && let Ok(cache) = self.cache.lock()
            && let Some(entry) = cache.get(agent_id.as_str())
            && now_ms.saturating_sub(entry.cached_at_ms) < CACHE_TTL_MS
        {
            return entry.snapshot.clone();
        }

        let snapshot = collect_for_agent(agent_id).await;
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(
                agent_id.as_str().to_string(),
                CachedQuota {
                    snapshot: snapshot.clone(),
                    cached_at_ms: unix_timestamp_ms(),
                },
            );
        }
        snapshot
    }

    pub async fn list_all_quotas(&self, force_refresh: bool) -> AgentSubscriptionQuotaList {
        let mut futures = Vec::with_capacity(USER_VISIBLE_AGENT_IDS.len());
        for raw_id in USER_VISIBLE_AGENT_IDS {
            if let Ok(agent_id) = AgentId::parse(*raw_id) {
                let service = self.clone();
                futures
                    .push(async move { service.get_agent_quota(&agent_id, force_refresh).await });
            }
        }
        let items = futures_util::future::join_all(futures).await;
        AgentSubscriptionQuotaList {
            items,
            fetched_at_ms: unix_timestamp_ms(),
        }
    }
}

fn agent_display_label(agent_id: &AgentId) -> String {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.id == *agent_id)
        .map(|definition| definition.label)
        .unwrap_or_else(|| agent_id.as_str().to_string())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn build_http_client() -> Option<reqwest::Client> {
    let builder =
        crate::network_proxy::async_client_builder().unwrap_or_else(|_| reqwest::Client::builder());
    builder
        .timeout(HTTP_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .ok()
}

fn empty_snapshot(
    agent_id: &AgentId,
    status: AgentQuotaStatus,
    source: &str,
    note: Option<String>,
) -> AgentSubscriptionQuota {
    AgentSubscriptionQuota {
        agent_id: agent_id.clone(),
        agent_label: agent_display_label(agent_id),
        status,
        source: source.to_string(),
        account_label: None,
        plan_label: None,
        auth_mode: None,
        windows: Vec::new(),
        balances: Vec::new(),
        details: Vec::new(),
        note,
        fetched_at_ms: unix_timestamp_ms(),
    }
}

async fn collect_for_agent(agent_id: &AgentId) -> AgentSubscriptionQuota {
    let Some(home) = home_dir() else {
        return empty_snapshot(
            agent_id,
            AgentQuotaStatus::Unavailable,
            "none",
            Some("Home directory is unavailable".to_string()),
        );
    };

    let result = tokio::time::timeout(
        Duration::from_secs(9),
        dispatch_agent_collector(agent_id, &home),
    )
    .await;

    match result {
        Ok(snapshot) => snapshot,
        Err(_) => empty_snapshot(
            agent_id,
            AgentQuotaStatus::Error,
            "timeout",
            Some("Timed out while querying native account quota".to_string()),
        ),
    }
}

async fn dispatch_agent_collector(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    match agent_id.as_str() {
        "claude" => collect_claude(agent_id, home).await,
        "codex" => collect_codex(agent_id, home).await,
        "gemini" => collect_gemini(agent_id, home).await,
        "antigravity" => collect_antigravity(agent_id, home).await,
        "copilot" => collect_copilot(agent_id, home).await,
        "cursor" => collect_cursor(agent_id, home).await,
        "grok" => collect_grok(agent_id, home).await,
        "zcode" => collect_zcode(agent_id, home).await,
        "kimi" => collect_kimi(agent_id, home).await,
        "deepseek-harness" => collect_deepseek_harness(agent_id, home).await,
        "hermes" => collect_hermes(agent_id, home).await,
        "cline" => collect_cline(agent_id, home).await,
        "opencode" => collect_opencode(agent_id, home).await,
        "pi" => collect_pi(agent_id, home).await,
        "codebuddy-code" => collect_codebuddy(agent_id, home).await,
        "devin" => collect_devin(agent_id, home).await,
        _ => empty_snapshot(
            agent_id,
            AgentQuotaStatus::Unavailable,
            "none",
            Some("No native subscription quota adapter is registered for this Agent".to_string()),
        ),
    }
}

fn read_json_file(path: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn read_text_file(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToString::to_string)
}

fn value_as_f64(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(number) = value.as_f64() {
        return number.is_finite().then_some(number);
    }
    if let Some(text) = value.as_str() {
        return text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    }
    None
}

fn parse_timestamp_ms(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_i64() {
        // Distinguish Unix seconds from Unix milliseconds.
        if number > 10_000_000_000 {
            return Some(number);
        }
        if number > 1_000_000_000 {
            return Some(number.saturating_mul(1_000));
        }
        return None;
    }
    if let Some(number) = value.as_f64()
        && number.is_finite()
        && number > 1_000_000_000.0
    {
        return if number > 10_000_000_000.0 {
            Some(number as i64)
        } else {
            Some((number * 1_000.0) as i64)
        };
    }
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(dt) = trimmed.parse::<DateTime<Utc>>() {
            return Some(dt.timestamp_millis());
        }
        if let Ok(num) = trimmed.parse::<i64>() {
            return if num > 10_000_000_000 {
                Some(num)
            } else if num > 1_000_000_000 {
                Some(num.saturating_mul(1_000))
            } else {
                None
            };
        }
    }
    None
}

fn decode_jwt_payload(token: &str) -> Option<Value> {
    let payload_segment = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_segment)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_segment))
        .ok()?;
    serde_json::from_slice(&decoded).ok()
}

fn title_case_plan(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace(['_', '-'], " ");
    normalized
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!(
                    "{}{}",
                    first.to_ascii_uppercase(),
                    chars.as_str().to_ascii_lowercase()
                ),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

async fn run_cli_capture(program: &str, args: &[&str]) -> Option<String> {
    run_cli_capture_with_timeout(program, args, CLI_TIMEOUT).await
}

async fn run_cli_capture_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn push_detail(details: &mut Vec<AgentQuotaDetailItem>, label: impl Into<String>, value: String) {
    let trimmed = value.trim();
    if !trimmed.is_empty() {
        details.push(AgentQuotaDetailItem {
            label: label.into(),
            value: trimmed.to_string(),
        });
    }
}

// ============================================================================
// 1. Claude Code
// ============================================================================

async fn collect_claude(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut creds_json = read_json_file(&claude_dir.join(".credentials.json"));

    #[cfg(target_os = "macos")]
    if creds_json.is_none()
        && let Some(raw) = run_cli_capture(
            "security",
            &[
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ],
        )
        .await
    {
        creds_json = serde_json::from_str(raw.trim()).ok();
    }

    let root_config = read_json_file(&home.join(".claude.json"));
    let oauth_account = root_config.as_ref().and_then(|v| v.get("oauthAccount"));
    let oauth_creds = creds_json.as_ref().and_then(|v| v.get("claudeAiOauth"));

    let account_label = non_empty_str(oauth_account.and_then(|v| v.get("emailAddress")))
        .or_else(|| non_empty_str(oauth_account.and_then(|v| v.get("displayName"))));
    let subscription_type = non_empty_str(oauth_creds.and_then(|v| v.get("subscriptionType")));
    let rate_limit_tier = non_empty_str(oauth_creds.and_then(|v| v.get("rateLimitTier")));
    let org_name = non_empty_str(oauth_account.and_then(|v| v.get("organizationName")));
    let access_token = non_empty_str(oauth_creds.and_then(|v| v.get("accessToken")));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );
    snapshot.account_label = account_label;
    snapshot.plan_label = subscription_type
        .as_deref()
        .map(title_case_plan)
        .filter(|s| !s.is_empty());

    if let Some(org) = org_name {
        push_detail(&mut snapshot.details, "Organization", org);
    }
    if let Some(tier) = rate_limit_tier {
        push_detail(&mut snapshot.details, "Rate limit tier", tier);
    }

    let Some(token) = access_token else {
        if std::env::var("ANTHROPIC_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.note = Some(
                "Using ANTHROPIC_API_KEY; subscription quota applies to OAuth sign-in".to_string(),
            );
        } else if snapshot.account_label.is_some() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.note = Some("Local account found without an active OAuth token".to_string());
        }
        return snapshot;
    };

    snapshot.auth_mode = Some("OAuth".to_string());
    if let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get("https://api.anthropic.com/api/oauth/usage")
            .header("Authorization", format!("Bearer {token}"))
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("Accept", "application/json")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = resp.json::<Value>().await
    {
        parse_claude_usage_payload(&payload, &mut snapshot);
        snapshot.status = AgentQuotaStatus::Available;
        snapshot.source = "oauth_api".to_string();
        return snapshot;
    }

    snapshot.status = AgentQuotaStatus::LocalOnly;
    snapshot.note = Some("Signed in via OAuth; live quota endpoint did not respond".to_string());
    snapshot
}

fn parse_claude_usage_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let known_windows = [
        ("five_hour", "5h window", Some(5 * 3600)),
        ("seven_day", "7d window", Some(7 * 86400)),
        ("seven_day_sonnet", "7d Sonnet", Some(7 * 86400)),
        ("seven_day_opus", "7d Opus", Some(7 * 86400)),
        ("seven_day_oauth_apps", "7d OAuth apps", Some(7 * 86400)),
    ];

    for (key, label, duration_secs) in known_windows {
        let Some(bucket) = payload.get(key).filter(|v| v.is_object()) else {
            continue;
        };
        let Some(utilization) = value_as_f64(bucket.get("utilization")) else {
            continue;
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            key,
            label,
            AgentQuotaWindowKind::RollingWindow,
            utilization,
        );
        window.window_seconds = duration_secs;
        window.resets_at_ms = parse_timestamp_ms(bucket.get("resets_at"));
        snapshot.windows.push(window);
    }

    if let Some(extra) = payload.get("extra_usage").filter(|v| v.is_object()) {
        let is_enabled = extra
            .get("is_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_enabled {
            let used = value_as_f64(extra.get("used_credits")).map(|v| v / 100.0);
            let limit = value_as_f64(extra.get("monthly_limit")).map(|v| v / 100.0);
            let currency =
                non_empty_str(extra.get("currency")).unwrap_or_else(|| "USD".to_string());
            if let Some(used_val) = used {
                let remaining = limit.map(|l| (l - used_val).max(0.0)).unwrap_or(0.0);
                snapshot.balances.push(AgentQuotaBalance {
                    label: "Extra usage".to_string(),
                    currency,
                    total: remaining,
                    granted: None,
                    topped_up: None,
                    used: Some(used_val),
                    limit,
                });
            }
            if let Some(util) = value_as_f64(extra.get("utilization")) {
                snapshot.windows.push(AgentQuotaWindow::from_used_percent(
                    "extra_usage",
                    "Monthly extra usage",
                    AgentQuotaWindowKind::BillingCycle,
                    util,
                ));
            }
        }
    }
}

// ============================================================================
// 2. Codex CLI
// ============================================================================

async fn collect_codex(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let auth_json = read_json_file(&codex_home.join("auth.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let Some(auth) = auth_json else {
        if std::env::var("OPENAI_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.note = Some(
                "Using OPENAI_API_KEY; subscription windows apply to ChatGPT OAuth".to_string(),
            );
        }
        return snapshot;
    };

    let auth_mode_raw = non_empty_str(auth.get("auth_mode"));
    let tokens = auth.get("tokens");
    let access_token = non_empty_str(tokens.and_then(|v| v.get("access_token")));
    let account_id = non_empty_str(tokens.and_then(|v| v.get("account_id")));
    let id_token = non_empty_str(tokens.and_then(|v| v.get("id_token")));

    if let Some(jwt) = id_token.as_deref().and_then(decode_jwt_payload) {
        snapshot.account_label = non_empty_str(jwt.get("email"));
        if let Some(plan) = non_empty_str(
            jwt.get("https://api.openai.com/auth")
                .and_then(|v| v.get("chatgpt_plan_type")),
        ) {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
    }

    if auth_mode_raw.as_deref() == Some("apikey")
        || (access_token.is_none() && non_empty_str(auth.get("OPENAI_API_KEY")).is_some())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note = Some("Configured with an OpenAI API key".to_string());
        return snapshot;
    }

    snapshot.auth_mode = Some("ChatGPT OAuth".to_string());

    if let Some(token) = access_token
        && let Some(client) = build_http_client()
    {
        let mut req = client
            .get("https://chatgpt.com/backend-api/wham/usage")
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json");
        if let Some(acc) = account_id.as_deref() {
            req = req.header("ChatGPT-Account-Id", acc);
        }
        if let Ok(resp) = req.send().await
            && resp.status().is_success()
            && let Ok(payload) = resp.json::<Value>().await
        {
            parse_codex_wham_payload(&payload, &mut snapshot);
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "oauth_api".to_string();
            return snapshot;
        }
    }

    // Fallback: inspect newest local Codex rollout session log for recent rate_limits event.
    if let Some(rate_limits) = find_latest_codex_session_rate_limits(&codex_home.join("sessions")) {
        parse_codex_session_rate_limits(&rate_limits, &mut snapshot);
        if !snapshot.windows.is_empty() || !snapshot.balances.is_empty() {
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "session_log".to_string();
            snapshot.note = Some("From latest local Codex session telemetry".to_string());
            return snapshot;
        }
    }

    snapshot.status = AgentQuotaStatus::LocalOnly;
    snapshot.note = Some("Signed in locally; live usage endpoint did not respond".to_string());
    snapshot
}

fn parse_codex_wham_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(payload.get("plan_type")) {
        snapshot.plan_label = Some(title_case_plan(&plan));
    }

    let parse_window = |obj: &Value, id: &str, default_label: &str| -> Option<AgentQuotaWindow> {
        let used = value_as_f64(obj.get("used_percent"))?;
        let secs = obj.get("limit_window_seconds").and_then(Value::as_u64);
        let label = match secs {
            Some(18000) => "5h window".to_string(),
            Some(604800) => "7d window".to_string(),
            Some(s) if s >= 86400 => format!("{}d window", s / 86400),
            Some(s) if s >= 3600 => format!("{}h window", s / 3600),
            _ => default_label.to_string(),
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            id,
            label,
            AgentQuotaWindowKind::RollingWindow,
            used,
        );
        window.window_seconds = secs;
        window.resets_at_ms = parse_timestamp_ms(obj.get("reset_at")).or_else(|| {
            obj.get("reset_after_seconds")
                .and_then(Value::as_i64)
                .map(|after| unix_timestamp_ms().saturating_add(after.saturating_mul(1_000)))
        });
        Some(window)
    };

    if let Some(rate_limit) = payload.get("rate_limit") {
        if let Some(primary) = rate_limit.get("primary_window").filter(|v| v.is_object())
            && let Some(window) = parse_window(primary, "primary", "Primary window")
        {
            snapshot.windows.push(window);
        }
        if let Some(secondary) = rate_limit.get("secondary_window").filter(|v| v.is_object())
            && let Some(window) = parse_window(secondary, "secondary", "Weekly window")
        {
            snapshot.windows.push(window);
        }
    }

    if let Some(review) = payload
        .get("code_review_rate_limit")
        .and_then(|v| v.get("primary_window"))
        .filter(|v| v.is_object())
        && let Some(mut window) = parse_window(review, "code_review", "Code review")
    {
        window.label = format!("Code review ({})", window.label);
        snapshot.windows.push(window);
    }

    if let Some(credits) = payload.get("credits").filter(|v| v.is_object()) {
        let unlimited = credits
            .get("unlimited")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if unlimited {
            push_detail(&mut snapshot.details, "Credits", "Unlimited".to_string());
        } else if let Some(balance) = value_as_f64(credits.get("balance")) {
            snapshot.balances.push(AgentQuotaBalance {
                label: "Credits".to_string(),
                currency: "USD".to_string(),
                total: balance,
                granted: None,
                topped_up: None,
                used: None,
                limit: None,
            });
        }
    }
}

fn find_latest_codex_session_rate_limits(sessions_dir: &Path) -> Option<Value> {
    if !sessions_dir.is_dir() {
        return None;
    }
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    collect_jsonl_files(sessions_dir, 4, &mut files);
    files.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (_, path) in files.into_iter().take(5) {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines().rev() {
            if !line.contains("rate_limits") {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(rl) = entry
                .get("payload")
                .and_then(|p| p.get("rate_limits"))
                .filter(|v| v.is_object())
            {
                return Some(rl.clone());
            }
        }
    }
    None
}

fn collect_jsonl_files(dir: &Path, depth: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_files(&path, depth - 1, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl")
            && let Ok(meta) = entry.metadata()
            && let Ok(modified) = meta.modified()
        {
            out.push((modified, path));
        }
    }
}

fn parse_codex_session_rate_limits(rl: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(rl.get("plan_type")) {
        snapshot.plan_label = Some(title_case_plan(&plan));
    }
    for (key, default_label) in [("primary", "5h window"), ("secondary", "7d window")] {
        let Some(obj) = rl.get(key).filter(|v| v.is_object()) else {
            continue;
        };
        let Some(used) = value_as_f64(obj.get("used_percent")) else {
            continue;
        };
        let mins = obj.get("window_minutes").and_then(Value::as_u64);
        let label = match mins {
            Some(300) => "5h window".to_string(),
            Some(10080) => "7d window".to_string(),
            Some(m) if m >= 1440 => format!("{}d window", m / 1440),
            Some(m) if m >= 60 => format!("{}h window", m / 60),
            _ => default_label.to_string(),
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            key,
            label,
            AgentQuotaWindowKind::RollingWindow,
            used,
        );
        window.window_seconds = mins.map(|m| m.saturating_mul(60));
        window.resets_at_ms = parse_timestamp_ms(obj.get("resets_at"));
        snapshot.windows.push(window);
    }
    if let Some(credits) = rl.get("credits").filter(|v| v.is_object())
        && let Some(balance) = value_as_f64(credits.get("balance"))
    {
        snapshot.balances.push(AgentQuotaBalance {
            label: "Credits".to_string(),
            currency: "USD".to_string(),
            total: balance,
            granted: None,
            topped_up: None,
            used: None,
            limit: None,
        });
    }
}

// ============================================================================
// 3. Gemini CLI & 4. Antigravity
// ============================================================================

async fn collect_gemini(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let gemini_dir = home.join(".gemini");
    let accounts = read_json_file(&gemini_dir.join("google_accounts.json"));
    let oauth_creds = read_json_file(&gemini_dir.join("oauth_creds.json"));
    let settings = read_json_file(&gemini_dir.join("settings.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );
    snapshot.account_label = non_empty_str(accounts.as_ref().and_then(|v| v.get("active")));

    if let Some(id_token) = non_empty_str(oauth_creds.as_ref().and_then(|v| v.get("id_token")))
        && snapshot.account_label.is_none()
        && let Some(jwt) = decode_jwt_payload(&id_token)
    {
        snapshot.account_label = non_empty_str(jwt.get("email"));
    }

    if let Some(model) = non_empty_str(
        settings
            .as_ref()
            .and_then(|v| v.get("model"))
            .and_then(|m| m.get("name").or(Some(m))),
    ) {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    let has_oauth = non_empty_str(oauth_creds.as_ref().and_then(|v| v.get("access_token")))
        .is_some()
        || non_empty_str(oauth_creds.as_ref().and_then(|v| v.get("refresh_token"))).is_some()
        || snapshot.account_label.is_some();

    if has_oauth {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Google OAuth".to_string());
        snapshot.note = Some(
            "Signed in with Google OAuth; Gemini CLI does not expose a non-interactive quota command"
                .to_string(),
        );
        return snapshot;
    }

    if std::env::var("GEMINI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note =
            Some("Using GEMINI_API_KEY; quota windows apply to Google OAuth login".to_string());
    }

    snapshot
}

async fn collect_antigravity(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let acp_token = read_json_file(&home.join(".gemini/antigravity-acp/acp_token.json"));
    let onboarding = read_json_file(&home.join(".gemini/antigravity-cli/cache/onboarding.json"));
    let google_accounts = read_json_file(&home.join(".gemini/google_accounts.json"));
    let has_cli_credential_scope = home
        .join(".config/antigravity/credential-user-scope")
        .is_file();

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let (log_email, log_auth_method) = read_antigravity_cli_log_account(home);
    snapshot.account_label =
        log_email.or_else(|| non_empty_str(google_accounts.as_ref().and_then(|v| v.get("active"))));

    let has_local_login = acp_token.is_some()
        || has_cli_credential_scope
        || onboarding
            .as_ref()
            .and_then(|v| v.get("onboardingComplete"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        || snapshot.account_label.is_some();

    if let Some(ref auth_method) = log_auth_method {
        snapshot.auth_mode = Some(format!("Google OAuth ({})", title_case_plan(auth_method)));
    } else if has_local_login {
        snapshot.auth_mode = Some("Google OAuth".to_string());
    }

    if let Some(pid) = non_empty_str(acp_token.as_ref().and_then(|v| v.get("project_id"))) {
        push_detail(&mut snapshot.details, "Project", pid);
    }

    // Query live quota strictly through the official `agy` CLI binary rather than
    // calling internal Google HTTP endpoints directly.
    let mut ran_official_cli = false;
    for candidate in antigravity_cli_candidates(home) {
        let Some(raw) = run_cli_capture_with_timeout(
            &candidate,
            &[
                "--print",
                "/quota",
                "--output-format",
                "json",
                "--print-timeout",
                "12s",
            ],
            ANTIGRAVITY_CLI_TIMEOUT,
        )
        .await
        else {
            continue;
        };
        ran_official_cli = true;
        if let Ok(payload) = serde_json::from_str::<Value>(&raw) {
            parse_antigravity_cli_quota_payload(&payload, &mut snapshot);
        }
        if !snapshot.windows.is_empty() {
            let (fresh_email, fresh_method) = read_antigravity_cli_log_account(home);
            if let Some(email) = fresh_email {
                snapshot.account_label = Some(email);
            }
            if snapshot.auth_mode.is_none() {
                snapshot.auth_mode = Some(
                    fresh_method
                        .as_deref()
                        .map(|m| format!("Google OAuth ({})", title_case_plan(m)))
                        .unwrap_or_else(|| "Antigravity CLI".to_string()),
                );
            }
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "cli_command".to_string();
            snapshot.note = None;
            return snapshot;
        }
        break;
    }

    if has_local_login {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some(if ran_official_cli {
            "Signed in locally; official agy CLI did not return active quota buckets".to_string()
        } else {
            "Signed in locally; install and sign in to the official agy CLI to inspect live quota"
                .to_string()
        });
    }

    snapshot
}

fn antigravity_cli_candidates(home: &Path) -> Vec<String> {
    let mut candidates = vec!["agy".to_string()];
    #[cfg(windows)]
    let binary_name = "agy.exe";
    #[cfg(not(windows))]
    let binary_name = "agy";

    for path in [
        home.join(".gemini/antigravity-cli/bin").join(binary_name),
        home.join(".gemini/antigravity/bin").join(binary_name),
        home.join(".local/bin").join(binary_name),
        #[cfg(unix)]
        PathBuf::from("/usr/local/bin/agy"),
        #[cfg(unix)]
        PathBuf::from("/opt/homebrew/bin/agy"),
    ] {
        if path.is_file() {
            candidates.push(path.to_string_lossy().into_owned());
        }
    }
    candidates
}

fn read_antigravity_cli_log_account(home: &Path) -> (Option<String>, Option<String>) {
    let log_path = home.join(".gemini/antigravity-cli/cli.log");
    let Some(content) = read_text_file(&log_path) else {
        return (None, None);
    };
    for line in content.lines().rev() {
        let Some(idx) = line.find("applyAuthResult:") else {
            continue;
        };
        let rest = &line[idx + "applyAuthResult:".len()..];
        let mut email = None;
        let mut auth_method = None;
        for part in rest.split(',') {
            let trimmed = part.trim();
            if let Some(val) = trimmed.strip_prefix("email=") {
                let v = val.trim();
                if !v.is_empty() {
                    email = Some(v.to_string());
                }
            } else if let Some(val) = trimmed.strip_prefix("authMethod=") {
                let v = val.trim();
                if !v.is_empty() {
                    auth_method = Some(v.to_string());
                }
            }
        }
        if email.is_some() || auth_method.is_some() {
            return (email, auth_method);
        }
    }
    (None, None)
}

fn shorten_antigravity_group_label(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("gemini models") {
        "Gemini".to_string()
    } else if trimmed.eq_ignore_ascii_case("claude and gpt models") {
        "Claude & GPT".to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_antigravity_window_meta(window_raw: &str, name_raw: &str) -> (String, Option<u64>, u8) {
    let lower = window_raw.trim().to_ascii_lowercase();
    let name_lower = name_raw.trim().to_ascii_lowercase();
    if lower == "5h" || name_lower.contains("five hour") || name_lower.contains("5-hour") {
        ("5h".to_string(), Some(5 * 3600), 0)
    } else if lower == "weekly" || lower == "7d" || name_lower.contains("weekly") {
        ("7d".to_string(), Some(7 * 86_400), 1)
    } else if !lower.is_empty() {
        (lower, None, 2)
    } else {
        (name_raw.trim().to_string(), None, 3)
    }
}

fn parse_antigravity_cli_quota_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(groups) = payload
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(Value::as_array)
    {
        for group in groups {
            let group_name =
                non_empty_str(group.get("name")).unwrap_or_else(|| "Quota".to_string());
            let group_short = shorten_antigravity_group_label(&group_name);

            if let Some(desc) = non_empty_str(group.get("description")) {
                let models_summary = desc
                    .strip_prefix("Models within this group:")
                    .map(str::trim)
                    .unwrap_or(desc.as_str());
                if !models_summary.is_empty() {
                    push_detail(
                        &mut snapshot.details,
                        group_short.clone(),
                        models_summary.to_string(),
                    );
                }
            }

            let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
                continue;
            };
            let mut group_windows: Vec<(u8, AgentQuotaWindow)> = Vec::new();
            for bucket in buckets {
                let Some(fraction) = value_as_f64(bucket.get("remaining_fraction")) else {
                    continue;
                };
                let remaining_pct = (fraction * 100.0).clamp(0.0, 100.0);
                let win_raw = non_empty_str(bucket.get("window")).unwrap_or_default();
                let name_raw = non_empty_str(bucket.get("name")).unwrap_or_default();
                let (win_short, window_seconds, sort_rank) =
                    parse_antigravity_window_meta(&win_raw, &name_raw);

                let id = non_empty_str(bucket.get("id"))
                    .unwrap_or_else(|| format!("{group_short}:{win_short}"));
                let label = format!("{group_short} · {win_short}");
                let mut window = AgentQuotaWindow::from_remaining_percent(
                    id,
                    label,
                    AgentQuotaWindowKind::RollingWindow,
                    remaining_pct,
                );
                window.window_seconds = window_seconds;
                // Official CLI reports Unix epoch 0 (1970-01-01T00:00:00Z) when a
                // 100%-remaining bucket has no active countdown window yet.
                window.resets_at_ms =
                    parse_timestamp_ms(bucket.get("reset_time")).filter(|&ms| ms > 0);
                window.detail = non_empty_str(bucket.get("description"));
                group_windows.push((sort_rank, window));
            }
            group_windows.sort_by_key(|(rank, _)| *rank);
            snapshot
                .windows
                .extend(group_windows.into_iter().map(|(_, w)| w));
        }
        if !snapshot.windows.is_empty() {
            return;
        }
    }

    // Fallback: parse TSV lines in `response` if `command.data.groups` is absent.
    let Some(response) = non_empty_str(payload.get("response")) else {
        return;
    };
    for (idx, line) in response.lines().enumerate() {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        let Some(pct) = cols[2].trim_end_matches('%').parse::<f64>().ok() else {
            continue;
        };
        let group_short = shorten_antigravity_group_label(cols[0]);
        let (win_short, window_seconds, _) = parse_antigravity_window_meta("", cols[1]);
        let mut window = AgentQuotaWindow::from_remaining_percent(
            format!("agy-tsv-{idx}"),
            format!("{group_short} · {win_short}"),
            AgentQuotaWindowKind::RollingWindow,
            pct,
        );
        window.window_seconds = window_seconds;
        if let Some(ts_col) = cols.get(3) {
            window.resets_at_ms = parse_timestamp_ms(Some(&Value::String((*ts_col).to_string())))
                .filter(|&ms| ms > 0);
        }
        snapshot.windows.push(window);
    }
}

// ============================================================================
// 5. GitHub Copilot
// ============================================================================

async fn collect_copilot(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );
    let (token, user_hint) = discover_github_copilot_token(home);
    snapshot.account_label = user_hint;

    let Some(token) = token else {
        return snapshot;
    };
    snapshot.auth_mode = Some("GitHub OAuth".to_string());

    if let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get("https://api.github.com/copilot_internal/user")
            .header("Authorization", format!("token {token}"))
            .header("Accept", "application/json")
            .header("Editor-Version", "Vibex/0.1")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = resp.json::<Value>().await
    {
        parse_copilot_user_payload(&payload, &mut snapshot);
        snapshot.status = AgentQuotaStatus::Available;
        snapshot.source = "oauth_api".to_string();
        return snapshot;
    }

    snapshot.status = AgentQuotaStatus::LocalOnly;
    snapshot.note =
        Some("GitHub credentials detected; Copilot quota endpoint did not respond".to_string());
    snapshot
}

fn discover_github_copilot_token(home: &Path) -> (Option<String>, Option<String>) {
    // 1. ~/.config/github-copilot/apps.json or hosts.json
    for file in [
        home.join(".config/github-copilot/apps.json"),
        home.join(".config/github-copilot/hosts.json"),
    ] {
        if let Some(Value::Object(map)) = read_json_file(&file) {
            for (_, entry) in map {
                if let Some(token) = non_empty_str(entry.get("oauth_token")) {
                    let user = non_empty_str(entry.get("user"));
                    return (Some(token), user);
                }
            }
        }
    }

    // 2. ~/.config/gh/hosts.yml
    if let Some(content) = read_text_file(&home.join(".config/gh/hosts.yml")) {
        let mut token = None;
        let mut user = None;
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("oauth_token:") {
                let clean = val.trim().trim_matches('"').trim_matches('\'');
                if !clean.is_empty() {
                    token = Some(clean.to_string());
                }
            } else if let Some(val) = trimmed.strip_prefix("user:") {
                let clean = val.trim().trim_matches('"').trim_matches('\'');
                if !clean.is_empty() {
                    user = Some(clean.to_string());
                }
            }
        }
        if token.is_some() {
            return (token, user);
        }
    }

    // 3. Environment variable fallback
    for var in ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return (Some(trimmed.to_string()), None);
            }
        }
    }

    (None, None)
}

fn parse_copilot_user_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(payload.get("copilot_plan")) {
        snapshot.plan_label = Some(format!("Copilot {}", title_case_plan(&plan)));
    } else if let Some(sku) = non_empty_str(payload.get("access_type_sku")) {
        snapshot.plan_label = Some(title_case_plan(&sku));
    }

    if snapshot.account_label.is_none() {
        snapshot.account_label = non_empty_str(payload.get("login"));
    }

    let reset_ms = parse_timestamp_ms(
        payload
            .get("quota_reset_date_utc")
            .or_else(|| payload.get("quota_reset_date")),
    );

    if let Some(snapshots) = payload.get("quota_snapshots").and_then(Value::as_object) {
        let specs = [
            ("premium_interactions", "Premium requests"),
            ("chat", "Chat"),
            ("completions", "Completions"),
        ];
        for (key, label) in specs {
            let Some(entry) = snapshots.get(key).filter(|v| v.is_object()) else {
                continue;
            };
            let unlimited = entry
                .get("unlimited")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let entitlement = value_as_f64(entry.get("entitlement"));
            let remaining = value_as_f64(entry.get("remaining"));
            let pct_remaining = value_as_f64(entry.get("percent_remaining"));
            let overage = value_as_f64(entry.get("overage_count")).unwrap_or(0.0);

            let used = match (entitlement, remaining) {
                (Some(limit), Some(rem)) => Some((limit - rem).max(0.0)),
                _ => None,
            };

            let mut window = if unlimited {
                AgentQuotaWindow {
                    id: key.to_string(),
                    label: label.to_string(),
                    kind: AgentQuotaWindowKind::BillingCycle,
                    used_percent: Some(0.0),
                    remaining_percent: Some(100.0),
                    used_amount: None,
                    limit_amount: None,
                    remaining_amount: None,
                    unit: Some("requests".to_string()),
                    unlimited: true,
                    window_seconds: None,
                    resets_at_ms: reset_ms,
                    detail: Some("Unlimited".to_string()),
                }
            } else {
                let rem_pct = pct_remaining
                    .or_else(|| match (remaining, entitlement) {
                        (Some(r), Some(e)) if e > 0.0 => Some((r / e) * 100.0),
                        _ => None,
                    })
                    .unwrap_or(0.0);
                let mut w = AgentQuotaWindow::from_remaining_percent(
                    key,
                    label,
                    AgentQuotaWindowKind::BillingCycle,
                    rem_pct,
                );
                w.used_amount = used;
                w.limit_amount = entitlement;
                w.remaining_amount = remaining;
                w.unit = Some("requests".to_string());
                w.resets_at_ms = reset_ms;
                if overage > 0.0 {
                    w.detail = Some(format!("Overage: {:.0}", overage));
                }
                w
            };
            if window.detail.is_none()
                && let (Some(rem), Some(lim)) = (window.remaining_amount, window.limit_amount)
            {
                window.detail = Some(format!("{:.0} / {:.0} left", rem, lim));
            }
            snapshot.windows.push(window);
        }
    }
}

// ============================================================================
// 6. Cursor
// ============================================================================

async fn collect_cursor(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(cfg) = read_json_file(&home.join(".config/cursor/cli-config.json")) {
        if let Some(auth) = cfg.get("authInfo") {
            snapshot.account_label =
                non_empty_str(auth.get("email")).or_else(|| non_empty_str(auth.get("displayName")));
        }
        if let Some(model) = non_empty_str(cfg.get("model").and_then(|m| m.get("displayName"))) {
            push_detail(&mut snapshot.details, "Default model", model);
        }
    }

    if let Some(raw) = run_cli_capture("cursor-agent", &["about", "--format", "json"]).await
        && let Ok(about) = serde_json::from_str::<Value>(&raw)
    {
        if let Some(email) = non_empty_str(about.get("userEmail")) {
            snapshot.account_label = Some(email);
        }
        if let Some(tier) = non_empty_str(about.get("subscriptionTier")) {
            snapshot.plan_label = Some(title_case_plan(&tier));
        }
        if let Some(version) = non_empty_str(about.get("cliVersion")) {
            push_detail(&mut snapshot.details, "CLI", version);
        }
        snapshot.source = "cli".to_string();
    }

    // Attempt live usage-summary if local auth token is available.
    if let Some(token) = discover_cursor_access_token(home)
        && let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get("https://cursor.com/api/usage-summary")
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = resp.json::<Value>().await
    {
        parse_cursor_usage_summary(&payload, &mut snapshot);
        snapshot.status = AgentQuotaStatus::Available;
        snapshot.auth_mode = Some("Cursor Account".to_string());
        snapshot.source = "oauth_api".to_string();
        return snapshot;
    }

    if snapshot.account_label.is_some() || snapshot.plan_label.is_some() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Cursor Account".to_string());
        snapshot.note = Some("Signed-in account detected via Cursor CLI".to_string());
    }
    snapshot
}

fn discover_cursor_access_token(home: &Path) -> Option<String> {
    if let Some(auth) = read_json_file(&home.join(".config/cursor/auth.json"))
        && let Some(token) =
            non_empty_str(auth.get("accessToken").or_else(|| auth.get("access_token")))
    {
        return Some(token);
    }

    // Check Cursor desktop state.vscdb if present.
    let db_candidates = [
        home.join(".config/Cursor/User/globalStorage/state.vscdb"),
        home.join("Library/Application Support/Cursor/User/globalStorage/state.vscdb"),
    ];
    for db_path in db_candidates {
        if !db_path.is_file() {
            continue;
        }
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            continue;
        };
        let mut stmt = match conn
            .prepare("SELECT value FROM ItemTable WHERE key = 'cursorAuth/accessToken' LIMIT 1")
        {
            Ok(stmt) => stmt,
            Err(_) => continue,
        };
        if let Ok(token) = stmt.query_row([], |row| row.get::<_, String>(0)) {
            let trimmed = token.trim().trim_matches('"');
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_cursor_usage_summary(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(payload.get("membershipType")) {
        snapshot.plan_label = Some(title_case_plan(&plan));
    }
    let reset_ms = parse_timestamp_ms(payload.get("billingCycleEnd"));
    if let Some(plan_usage) = payload
        .get("individualUsage")
        .and_then(|v| v.get("plan"))
        .filter(|v| v.is_object())
    {
        let used = value_as_f64(plan_usage.get("used"));
        let limit = value_as_f64(plan_usage.get("limit"));
        let pct =
            value_as_f64(plan_usage.get("totalPercentUsed")).or_else(|| match (used, limit) {
                (Some(u), Some(l)) if l > 0.0 => Some((u / l) * 100.0),
                _ => None,
            });
        if let Some(used_pct) = pct {
            let mut window = AgentQuotaWindow::from_used_percent(
                "plan_cycle",
                "Billing cycle",
                AgentQuotaWindowKind::BillingCycle,
                used_pct,
            );
            window.used_amount = used;
            window.limit_amount = limit;
            window.remaining_amount = match (used, limit) {
                (Some(u), Some(l)) => Some((l - u).max(0.0)),
                _ => None,
            };
            window.resets_at_ms = reset_ms;
            snapshot.windows.push(window);
        }
    }
}

// ============================================================================
// 7. Grok CLI
// ============================================================================

async fn collect_grok(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&home.join(".grok/auth.json"))
        && let Some((_, entry)) = map.into_iter().next()
    {
        snapshot.account_label =
            non_empty_str(entry.get("email")).or_else(|| non_empty_str(entry.get("first_name")));
        let auth_mode = non_empty_str(entry.get("auth_mode"));
        snapshot.auth_mode = auth_mode
            .as_deref()
            .map(title_case_plan)
            .or_else(|| Some("OAuth".to_string()));
        if let Some(principal) = non_empty_str(entry.get("principal_type")) {
            snapshot.plan_label = Some(title_case_plan(&principal));
        }
        if let Some(team) = non_empty_str(entry.get("team_id")) {
            push_detail(&mut snapshot.details, "Team", team);
        }
        snapshot.status = AgentQuotaStatus::LocalOnly;
    }

    // Try live `grok usage --json` when Grok's background leader daemon is active.
    if let Some(raw) = run_cli_capture("grok", &["usage", "--json"]).await
        && let Ok(payload) = serde_json::from_str::<Value>(&raw)
    {
        parse_grok_usage_payload(&payload, &mut snapshot);
        if !snapshot.windows.is_empty() || !snapshot.balances.is_empty() {
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "cli".to_string();
            return snapshot;
        }
    }

    if snapshot.status == AgentQuotaStatus::LocalOnly {
        snapshot.note = Some(
            "Signed in via Grok CLI; live plan usage is exposed while a Grok session is active"
                .to_string(),
        );
    } else if std::env::var("XAI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note = Some("Configured with XAI_API_KEY".to_string());
    }
    snapshot
}

fn parse_grok_usage_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(payload.get("plan").or_else(|| payload.get("planName"))) {
        snapshot.plan_label = Some(title_case_plan(&plan));
    }
    if let Some(windows) = payload
        .get("windows")
        .or_else(|| payload.get("limits"))
        .and_then(Value::as_array)
    {
        for (idx, item) in windows.iter().enumerate() {
            let label = non_empty_str(item.get("label").or_else(|| item.get("name")))
                .unwrap_or_else(|| format!("Window {}", idx + 1));
            if let Some(used_pct) =
                value_as_f64(item.get("usedPercent").or_else(|| item.get("used_percent")))
            {
                let mut w = AgentQuotaWindow::from_used_percent(
                    format!("grok_{idx}"),
                    label,
                    AgentQuotaWindowKind::RollingWindow,
                    used_pct,
                );
                w.resets_at_ms =
                    parse_timestamp_ms(item.get("resetsAt").or_else(|| item.get("resets_at")));
                snapshot.windows.push(w);
            } else if let Some(rem_pct) = value_as_f64(
                item.get("remainingPercent")
                    .or_else(|| item.get("remaining_percent")),
            ) {
                let mut w = AgentQuotaWindow::from_remaining_percent(
                    format!("grok_{idx}"),
                    label,
                    AgentQuotaWindowKind::RollingWindow,
                    rem_pct,
                );
                w.resets_at_ms =
                    parse_timestamp_ms(item.get("resetsAt").or_else(|| item.get("resets_at")));
                snapshot.windows.push(w);
            }
        }
    }
}

// ============================================================================
// 8. ZCode
// ============================================================================

async fn collect_zcode(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let zcode_dir = home.join(".zcode/v2");
    let creds = read_json_file(&zcode_dir.join("credentials.json"));
    let cache = read_json_file(&zcode_dir.join("coding-plan-cache.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let active_provider =
        non_empty_str(creds.as_ref().and_then(|v| v.get("oauth:active_provider")));
    if let Some(ref provider) = active_provider {
        push_detail(&mut snapshot.details, "Provider", title_case_plan(provider));
    }

    if let Some(user_info) = creds.as_ref().and_then(|v| {
        v.get("oauth:bigmodel:user_info")
            .or_else(|| v.get("oauth:zai:user_info"))
    }) {
        let parsed = match user_info {
            Value::String(raw) => serde_json::from_str::<Value>(raw).ok(),
            other => Some(other.clone()),
        };
        if let Some(info) = parsed {
            snapshot.account_label = non_empty_str(
                info.get("nickname")
                    .or_else(|| info.get("name"))
                    .or_else(|| info.get("phone"))
                    .or_else(|| info.get("email")),
            );
            if let Some(plan) = non_empty_str(info.get("plan").or_else(|| info.get("vipLevel"))) {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
        }
    }

    if let Some(items) = cache
        .as_ref()
        .and_then(|v| v.get("entryStatus"))
        .and_then(|v| v.get("items"))
        .and_then(Value::as_array)
    {
        let active_plans: Vec<String> = items
            .iter()
            .filter_map(|item| {
                let status = non_empty_str(item.get("status"))?;
                if status.eq_ignore_ascii_case("active")
                    || status.eq_ignore_ascii_case("subscribed")
                    || item.get("active").and_then(Value::as_bool) == Some(true)
                {
                    non_empty_str(item.get("name").or_else(|| item.get("provider")))
                } else {
                    None
                }
            })
            .collect();
        if !active_plans.is_empty() && snapshot.plan_label.is_none() {
            snapshot.plan_label = Some(active_plans.join(" · "));
        }
    }

    let token = non_empty_str(
        creds
            .as_ref()
            .and_then(|v| v.get("oauth:bigmodel:access_token")),
    )
    .or_else(|| non_empty_str(creds.as_ref().and_then(|v| v.get("oauth:zai:access_token"))))
    .or_else(|| non_empty_str(creds.as_ref().and_then(|v| v.get("zcodejwttoken"))));

    let Some(token) = token else {
        if snapshot.account_label.is_some() || snapshot.plan_label.is_some() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
        }
        return snapshot;
    };

    snapshot.auth_mode = Some("Coding Plan OAuth".to_string());

    let endpoint = if active_provider
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("zai"))
    {
        "https://api.z.ai/api/monitor/usage/quota/limit"
    } else {
        "https://open.bigmodel.cn/api/monitor/usage/quota/limit"
    };

    if let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get(endpoint)
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = resp.json::<Value>().await
    {
        parse_zcode_quota_payload(&payload, &mut snapshot);
        if !snapshot.windows.is_empty() {
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "oauth_api".to_string();
            return snapshot;
        }
    }

    snapshot.status = AgentQuotaStatus::LocalOnly;
    snapshot.note = Some(
        "ZCode account found locally; Coding Plan quota endpoint did not return windows"
            .to_string(),
    );
    snapshot
}

fn parse_zcode_quota_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let data = payload.get("data").unwrap_or(payload);
    if let Some(level) = non_empty_str(data.get("level").or_else(|| data.get("planName"))) {
        snapshot.plan_label = Some(title_case_plan(&level));
    }
    let Some(limits) = data.get("limits").and_then(Value::as_array) else {
        return;
    };
    for (idx, item) in limits.iter().enumerate() {
        let kind_str = non_empty_str(item.get("type")).unwrap_or_default();
        let unit_num = item.get("unit").and_then(Value::as_u64);
        let number = item.get("number").and_then(Value::as_u64);
        let label = match (kind_str.as_str(), unit_num, number) {
            ("TOKENS_LIMIT", Some(3), Some(n)) => format!("{n}h token window"),
            ("TOKENS_LIMIT", Some(6), Some(n)) => format!("{n}d token window"),
            ("TOKENS_LIMIT", _, _) => "Token window".to_string(),
            ("TIME_LIMIT", _, _) => "Tool / MCP calls".to_string(),
            _ => format!("Quota {}", idx + 1),
        };
        let used_pct = value_as_f64(item.get("percentage"));
        let used_amt = value_as_f64(item.get("currentValue"));
        let limit_amt = value_as_f64(item.get("usage"));
        let remaining_amt = value_as_f64(item.get("remaining"));
        let pct = used_pct.or_else(|| match (used_amt, limit_amt) {
            (Some(u), Some(l)) if l > 0.0 => Some((u / l) * 100.0),
            _ => None,
        });
        let Some(pct) = pct else {
            continue;
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            format!("zcode_{idx}"),
            label,
            AgentQuotaWindowKind::RollingWindow,
            pct,
        );
        window.used_amount = used_amt;
        window.limit_amount = limit_amt;
        window.remaining_amount = remaining_amt;
        window.resets_at_ms = parse_timestamp_ms(item.get("nextResetTime"));
        snapshot.windows.push(window);
    }
}

// ============================================================================
// 9. Kimi CLI
// ============================================================================

async fn collect_kimi(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let kimi_home = std::env::var_os("KIMI_CODE_HOME")
        .or_else(|| std::env::var_os("KIMI_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".kimi"));
    let creds = read_json_file(&kimi_home.join("credentials/kimi-code.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );
    let Some(token) = non_empty_str(creds.as_ref().and_then(|v| v.get("access_token"))) else {
        if std::env::var("MOONSHOT_API_KEY")
            .or_else(|_| std::env::var("KIMI_API_KEY"))
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.note = Some("Configured with an API key".to_string());
        }
        return snapshot;
    };

    snapshot.auth_mode = Some("Kimi OAuth".to_string());
    if let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get("https://api.kimi.com/coding/v1/usages")
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = resp.json::<Value>().await
    {
        parse_kimi_usage_payload(&payload, &mut snapshot);
        snapshot.status = AgentQuotaStatus::Available;
        snapshot.source = "oauth_api".to_string();
        return snapshot;
    }

    snapshot.status = AgentQuotaStatus::LocalOnly;
    snapshot.note = Some("Kimi OAuth credentials found; usage API did not respond".to_string());
    snapshot
}

fn parse_kimi_usage_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(user) = payload.get("user") {
        snapshot.account_label = non_empty_str(user.get("email").or_else(|| user.get("name")));
        if let Some(level) = non_empty_str(user.get("membership").and_then(|m| m.get("level"))) {
            let clean = level.strip_prefix("LEVEL_").unwrap_or(&level);
            snapshot.plan_label = Some(title_case_plan(clean));
        }
    }

    let parse_bucket = |obj: &Value,
                        id: &str,
                        label: String,
                        kind: AgentQuotaWindowKind|
     -> Option<AgentQuotaWindow> {
        let limit = value_as_f64(obj.get("limit"))?;
        let used = value_as_f64(obj.get("used"));
        let remaining = value_as_f64(obj.get("remaining"));
        let used_val = used.or_else(|| remaining.map(|r| (limit - r).max(0.0)))?;
        let rem_val = remaining.unwrap_or_else(|| (limit - used_val).max(0.0));
        let used_pct = if limit > 0.0 {
            (used_val / limit) * 100.0
        } else {
            0.0
        };
        let mut window = AgentQuotaWindow::from_used_percent(id, label, kind, used_pct);
        window.used_amount = Some(used_val);
        window.limit_amount = Some(limit);
        window.remaining_amount = Some(rem_val);
        window.resets_at_ms = parse_timestamp_ms(obj.get("resetTime"));
        Some(window)
    };

    if let Some(usage) = payload.get("usage").filter(|v| v.is_object())
        && let Some(window) = parse_bucket(
            usage,
            "kimi_overall",
            "Overall allowance".to_string(),
            AgentQuotaWindowKind::BillingCycle,
        )
    {
        snapshot.windows.push(window);
    }

    if let Some(limits) = payload.get("limits").and_then(Value::as_array) {
        for (idx, item) in limits.iter().enumerate() {
            let detail = item.get("detail").unwrap_or(item);
            let window_obj = item.get("window");
            let duration = window_obj
                .and_then(|w| w.get("duration"))
                .and_then(Value::as_u64);
            let unit = non_empty_str(window_obj.and_then(|w| w.get("timeUnit")));
            let label = match (duration, unit.as_deref()) {
                (Some(d), Some(u)) if u.contains("HOUR") => format!("{d}h window"),
                (Some(d), Some(u)) if u.contains("MINUTE") => format!("{d}m window"),
                (Some(d), Some(u)) if u.contains("DAY") => format!("{d}d window"),
                _ => format!("Rolling window {}", idx + 1),
            };
            if let Some(window) = parse_bucket(
                detail,
                &format!("kimi_limit_{idx}"),
                label,
                AgentQuotaWindowKind::RollingWindow,
            ) {
                snapshot.windows.push(window);
            }
        }
    }
}

// ============================================================================
// 10. DeepSeek Harness
// ============================================================================

async fn collect_deepseek_harness(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dsh_home = std::env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(model_cfg) = read_json_file(&dsh_home.join("acp-standalone-model.json"))
        && let Some(model) =
            non_empty_str(model_cfg.get("model").or_else(|| model_cfg.get("model_id")))
    {
        push_detail(&mut snapshot.details, "Standalone model", model);
    }

    let api_key = discover_deepseek_api_key(&dsh_home);
    let Some(api_key) = api_key else {
        if dsh_home.join("settings.yaml").is_file() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.note =
                Some("DeepSeek Harness settings found without a DeepSeek API key".to_string());
        }
        return snapshot;
    };

    snapshot.auth_mode = Some("API Key".to_string());
    if let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get("https://api.deepseek.com/user/balance")
            .header("Authorization", format!("Bearer {api_key}"))
            .header("Accept", "application/json")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = resp.json::<Value>().await
    {
        parse_deepseek_balance_payload(&payload, &mut snapshot);
        if !snapshot.balances.is_empty() {
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "balance_api".to_string();
            return snapshot;
        }
    }

    snapshot.status = AgentQuotaStatus::ApiKeyOnly;
    snapshot.note =
        Some("DeepSeek API key configured; balance endpoint did not return balances".to_string());
    snapshot
}

fn discover_deepseek_api_key(dsh_home: &Path) -> Option<String> {
    if let Some(raw) = read_text_file(&dsh_home.join(".credentials.yaml")) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            if let Some((key, val)) = trimmed.split_once(':') {
                let k = key.trim().to_ascii_lowercase();
                if k == "api_key" || k == "deepseek_api_key" {
                    let clean = val.trim().trim_matches('"').trim_matches('\'');
                    if !clean.is_empty() && clean != "null" {
                        return Some(clean.to_string());
                    }
                }
            }
        }
    }
    std::env::var("DEEPSEEK_API_KEY")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_deepseek_balance_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(available) = payload.get("is_available").and_then(Value::as_bool) {
        push_detail(
            &mut snapshot.details,
            "Account status",
            if available { "Available" } else { "Exhausted" }.to_string(),
        );
    }
    if let Some(infos) = payload.get("balance_infos").and_then(Value::as_array) {
        for info in infos {
            let currency = non_empty_str(info.get("currency")).unwrap_or_else(|| "CNY".to_string());
            let Some(total) = value_as_f64(info.get("total_balance")) else {
                continue;
            };
            snapshot.balances.push(AgentQuotaBalance {
                label: format!("Balance ({currency})"),
                currency,
                total,
                granted: value_as_f64(info.get("granted_balance")),
                topped_up: value_as_f64(info.get("topped_up_balance")),
                used: None,
                limit: None,
            });
        }
    }
}

// ============================================================================
// 11. Hermes Agent
// ============================================================================

async fn collect_hermes(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let hermes_dir = home.join(".hermes");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let Some(auth) = read_json_file(&hermes_dir.join("auth.json")) else {
        return snapshot;
    };

    parse_hermes_auth_payload(&auth, &mut snapshot);
    snapshot
}

fn parse_hermes_auth_payload(auth: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let active_provider = non_empty_str(auth.get("active_provider"));
    if let Some(ref provider) = active_provider {
        snapshot.plan_label = Some(title_case_plan(provider));
    }

    let mut total_pool_entries = 0usize;
    let mut healthy_entries = 0usize;
    let mut total_requests = 0u64;

    if let Some(pool) = auth.get("credential_pool").and_then(Value::as_object) {
        for (provider_name, entries) in pool {
            let Some(list) = entries.as_array() else {
                continue;
            };
            for entry in list {
                total_pool_entries += 1;
                let label = non_empty_str(entry.get("label"))
                    .unwrap_or_else(|| format!("{provider_name} #{total_pool_entries}"));
                let status =
                    non_empty_str(entry.get("last_status")).unwrap_or_else(|| "ok".to_string());
                let reqs = entry
                    .get("request_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                total_requests = total_requests.saturating_add(reqs);
                let is_healthy = !status.eq_ignore_ascii_case("rate_limited")
                    && !status.eq_ignore_ascii_case("error");
                if is_healthy {
                    healthy_entries += 1;
                }
                if snapshot.account_label.is_none() {
                    snapshot.account_label = Some(label.clone());
                }
                let detail_val = if reqs > 0 {
                    format!("{status} · {reqs} reqs")
                } else {
                    status
                };
                push_detail(&mut snapshot.details, label, detail_val);
            }
        }
    }

    if total_pool_entries > 0 {
        snapshot.auth_mode = Some("Credential Pool".to_string());
        snapshot.status = AgentQuotaStatus::Available;
        let pct = (healthy_entries as f64 / total_pool_entries as f64) * 100.0;
        let mut window = AgentQuotaWindow::from_remaining_percent(
            "hermes_pool",
            "Healthy credentials",
            AgentQuotaWindowKind::RateLimit,
            pct,
        );
        window.remaining_amount = Some(healthy_entries as f64);
        window.limit_amount = Some(total_pool_entries as f64);
        window.used_amount = Some((total_pool_entries - healthy_entries) as f64);
        window.unit = Some("accounts".to_string());
        window.detail = Some(format!(
            "{healthy_entries}/{total_pool_entries} ready · {total_requests} reqs"
        ));
        snapshot.windows.push(window);
        return;
    }

    if let Some(providers) = auth.get("providers").and_then(Value::as_object)
        && !providers.is_empty()
    {
        let names = providers.keys().cloned().collect::<Vec<_>>().join(", ");
        snapshot.auth_mode = Some("Provider Auth".to_string());
        snapshot.status = AgentQuotaStatus::LocalOnly;
        push_detail(&mut snapshot.details, "Configured providers", names);
    }
}

// ============================================================================
// 12. Cline
// ============================================================================

async fn collect_cline(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let data_dir = home.join(".cline/data");
    let global_state = read_json_file(&data_dir.join("globalState.json"));
    let secrets = read_json_file(&data_dir.join("secrets.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(state) = global_state.as_ref() {
        if let Some(provider) = non_empty_str(state.get("actModeApiProvider")) {
            snapshot.plan_label = Some(title_case_plan(&provider));
            push_detail(&mut snapshot.details, "Act provider", provider);
        }
        if let Some(model) = non_empty_str(state.get("actModeApiModelId")) {
            push_detail(&mut snapshot.details, "Act model", model);
        }
        if let Some(plan_model) = non_empty_str(state.get("planModeApiModelId")) {
            push_detail(&mut snapshot.details, "Plan model", plan_model);
        }
    }

    let cline_account_token = secrets.as_ref().and_then(|s| {
        non_empty_str(
            s.get("clineAccountId")
                .or_else(|| s.get("cline:clineAccountId"))
                .or_else(|| s.get("clineApiKey")),
        )
    });

    if let Some(token) = cline_account_token {
        snapshot.auth_mode = Some("Cline Account".to_string());
        if let Some(client) = build_http_client()
            && let Ok(resp) = client
                .get("https://api.cline.bot/api/v1/users/me")
                .header("Authorization", format!("Bearer {token}"))
                .header("Accept", "application/json")
                .send()
                .await
            && resp.status().is_success()
            && let Ok(payload) = resp.json::<Value>().await
        {
            let data = payload.get("data").unwrap_or(&payload);
            snapshot.account_label =
                non_empty_str(data.get("email").or_else(|| data.get("displayName")));
            if let Some(balance) = value_as_f64(data.get("balance").or_else(|| data.get("credits")))
            {
                snapshot.balances.push(AgentQuotaBalance {
                    label: "Cline Credits".to_string(),
                    currency: "USD".to_string(),
                    total: balance,
                    granted: None,
                    topped_up: None,
                    used: None,
                    limit: None,
                });
                snapshot.status = AgentQuotaStatus::Available;
                snapshot.source = "oauth_api".to_string();
                return snapshot;
            }
        }
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some("Cline account credentials detected locally".to_string());
        return snapshot;
    }

    if let Some(Value::Object(map)) = secrets {
        let configured_keys: Vec<String> = map
            .iter()
            .filter(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            .map(|(k, _)| k.trim_end_matches("ApiKey").to_string())
            .collect();
        if !configured_keys.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            push_detail(
                &mut snapshot.details,
                "Key providers",
                configured_keys.join(", "),
            );
            snapshot.note = Some("Configured with direct provider API keys".to_string());
            return snapshot;
        }
    }

    if !snapshot.details.is_empty() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some("Local Cline configuration found".to_string());
    }
    snapshot
}

// ============================================================================
// 13. OpenCode
// ============================================================================

async fn collect_opencode(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&home.join(".local/share/opencode/auth.json"))
    {
        let mut oauth_providers = Vec::new();
        let mut api_providers = Vec::new();
        for (provider, entry) in map {
            let kind = non_empty_str(entry.get("type")).unwrap_or_default();
            if kind.eq_ignore_ascii_case("oauth") {
                oauth_providers.push(provider);
            } else {
                api_providers.push(provider);
            }
        }
        if !oauth_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.plan_label = Some(oauth_providers.join(" · "));
            push_detail(
                &mut snapshot.details,
                "OAuth providers",
                oauth_providers.join(", "),
            );
        } else if !api_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(api_providers.join(" · "));
            push_detail(
                &mut snapshot.details,
                "API providers",
                api_providers.join(", "),
            );
        }
    }

    if let Some(cfg) = read_json_file(&home.join(".config/opencode/opencode.json"))
        && let Some(model) = non_empty_str(cfg.get("model"))
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    // Optionally surface 7d stats reported by OpenCode CLI itself.
    if let Some(raw) = run_cli_capture("opencode", &["stats", "--days", "7"]).await {
        parse_opencode_stats_text(&raw, &mut snapshot);
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "OpenCode routes through configured provider accounts without a unified quota API"
                .to_string(),
        );
    }
    snapshot
}

fn parse_opencode_stats_text(raw: &str, snapshot: &mut AgentSubscriptionQuota) {
    for line in raw.lines() {
        let cleaned = line.replace(['│', '┌', '┐', '└', '┘', '─', '├', '┤'], " ");
        let trimmed = cleaned.trim();
        for prefix in [
            "Sessions",
            "Messages",
            "Total Cost",
            "Input",
            "Output",
            "Cache Read",
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let value = rest.trim().trim_start_matches(':').trim();
                if !value.is_empty() && value != "0" && value != "$0.00" {
                    push_detail(
                        &mut snapshot.details,
                        format!("CLI 7d {prefix}"),
                        value.to_string(),
                    );
                }
            }
        }
    }
}

// ============================================================================
// 14. Pi
// ============================================================================

async fn collect_pi(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let pi_dir = home.join(".pi/agent");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&pi_dir.join("auth.json")) {
        let mut oauth = Vec::new();
        let mut api = Vec::new();
        for (provider, entry) in map {
            let kind = non_empty_str(entry.get("type")).unwrap_or_default();
            if kind.eq_ignore_ascii_case("oauth") {
                oauth.push(provider);
            } else {
                api.push(provider);
            }
        }
        if !oauth.is_empty() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.plan_label = Some(oauth.join(" · "));
            push_detail(&mut snapshot.details, "OAuth providers", oauth.join(", "));
        } else if !api.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(api.join(" · "));
            push_detail(&mut snapshot.details, "API providers", api.join(", "));
        }
    }

    if let Some(settings) = read_json_file(&pi_dir.join("settings.json")) {
        if let Some(provider) = non_empty_str(settings.get("defaultProvider")) {
            push_detail(&mut snapshot.details, "Default provider", provider);
        }
        if let Some(model) = non_empty_str(settings.get("defaultModel")) {
            push_detail(&mut snapshot.details, "Default model", model);
        }
    }

    if snapshot.status.has_account_presence() {
        snapshot.note = Some("Multi-provider Pi auth detected locally".to_string());
    }
    snapshot
}

// ============================================================================
// 15. CodeBuddy Code
// ============================================================================

async fn collect_codebuddy(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dir = home.join(".codebuddy");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(user_state) = read_json_file(&dir.join("user-state.json")) {
        snapshot.account_label = non_empty_str(
            user_state
                .get("email")
                .or_else(|| user_state.get("username"))
                .or_else(|| user_state.get("userName"))
                .or_else(|| user_state.get("uid")),
        );
        if let Some(plan) = non_empty_str(
            user_state
                .get("plan")
                .or_else(|| user_state.get("tier"))
                .or_else(|| user_state.get("subscription")),
        ) {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
    }

    if let Some(settings) = read_json_file(&dir.join("settings.json"))
        && let Some(model) = non_empty_str(
            settings
                .get("model")
                .or_else(|| settings.get("defaultModel")),
        )
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    // Inspect CodeBuddy local_storage JSON files for login presence without exposing tokens.
    let storage_dir = dir.join("local_storage");
    if storage_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(&storage_dir)
    {
        for entry in entries.flatten().take(12) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(val) = read_json_file(&path) else {
                continue;
            };
            if snapshot.account_label.is_none() {
                snapshot.account_label = non_empty_str(
                    val.get("email")
                        .or_else(|| val.get("nickName"))
                        .or_else(|| val.get("userName")),
                );
            }
            if snapshot.plan_label.is_none()
                && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("vipType")))
            {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
        }
    }

    if snapshot.account_label.is_some() || snapshot.plan_label.is_some() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("CodeBuddy Account".to_string());
        snapshot.note =
            Some("CodeBuddy local state found; CLI does not expose a public quota API".to_string());
    } else if dir.is_dir() && !snapshot.details.is_empty() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some("CodeBuddy configuration found locally".to_string());
    }
    snapshot
}

// ============================================================================
// 16. Devin CLI
// ============================================================================

async fn collect_devin(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    for candidate in [
        home.join(".devin/auth.json"),
        home.join(".devin/config.json"),
        home.join(".config/devin/auth.json"),
        home.join(".config/devin/config.json"),
    ] {
        if let Some(val) = read_json_file(&candidate) {
            if snapshot.account_label.is_none() {
                snapshot.account_label = non_empty_str(
                    val.get("email")
                        .or_else(|| val.get("user"))
                        .or_else(|| val.get("org")),
                );
            }
            if snapshot.plan_label.is_none()
                && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("tier")))
            {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
            if snapshot.account_label.is_some()
                || val.get("access_token").is_some()
                || val.get("token").is_some()
            {
                snapshot.status = AgentQuotaStatus::LocalOnly;
                snapshot.auth_mode = Some("Devin Account".to_string());
            }
        }
    }

    if let Some(raw) = run_cli_capture("devin", &["auth", "status"]).await {
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Logged in as")
                && snapshot.account_label.is_none()
            {
                snapshot.account_label =
                    Some(rest.trim().trim_start_matches(':').trim().to_string());
                snapshot.status = AgentQuotaStatus::LocalOnly;
                snapshot.auth_mode = Some("Devin Account".to_string());
                snapshot.source = "cli".to_string();
            }
        }
    }

    if snapshot.status == AgentQuotaStatus::LocalOnly && snapshot.note.is_none() {
        snapshot.note = Some(
            "Signed in to Devin CLI; live ACU quota is shown in the Devin dashboard".to_string(),
        );
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_oauth_usage_windows_and_extra_usage() {
        let payload = serde_json::json!({
            "five_hour": {
                "utilization": 24.5,
                "resets_at": "2026-11-29T18:00:00Z"
            },
            "seven_day": {
                "utilization": 61.0,
                "resets_at": "2026-12-03T00:00:00Z"
            },
            "seven_day_sonnet": {
                "utilization": 12.0,
                "resets_at": "2026-12-03T00:00:00Z"
            },
            "extra_usage": {
                "is_enabled": true,
                "monthly_limit": 5000,
                "used_credits": 1250,
                "utilization": 25.0,
                "currency": "USD"
            }
        });
        let agent_id = AgentId::parse("claude").unwrap();
        let mut snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "oauth_api", None);
        parse_claude_usage_payload(&payload, &mut snapshot);

        assert_eq!(snapshot.windows.len(), 4);
        assert_eq!(snapshot.windows[0].label, "5h window");
        assert_eq!(snapshot.windows[0].effective_used_percent(), Some(24.5));
        assert_eq!(
            snapshot.windows[0].effective_remaining_percent(),
            Some(75.5)
        );
        assert!(snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(snapshot.balances.len(), 1);
        assert!((snapshot.balances[0].total - 37.5).abs() < 0.01);
    }

    #[test]
    fn parses_codex_wham_payload_and_credits() {
        let payload = serde_json::json!({
            "plan_type": "pro",
            "rate_limit": {
                "primary_window": {
                    "used_percent": 15.0,
                    "limit_window_seconds": 18000,
                    "reset_at": 1795970000
                },
                "secondary_window": {
                    "used_percent": 42.0,
                    "limit_window_seconds": 604800,
                    "reset_at": 1796500000
                }
            },
            "credits": {
                "has_credits": true,
                "unlimited": false,
                "balance": "19.50"
            }
        });
        let agent_id = AgentId::parse("codex").unwrap();
        let mut snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "oauth_api", None);
        parse_codex_wham_payload(&payload, &mut snapshot);

        assert_eq!(snapshot.plan_label.as_deref(), Some("Pro"));
        assert_eq!(snapshot.windows.len(), 2);
        assert_eq!(snapshot.windows[0].label, "5h window");
        assert_eq!(snapshot.windows[1].label, "7d window");
        assert_eq!(snapshot.balances.len(), 1);
        assert!((snapshot.balances[0].total - 19.5).abs() < 0.01);
    }

    #[test]
    fn parses_antigravity_cli_quota_json_and_tsv_fallback() {
        let payload = serde_json::json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "description": "Models within this group: Gemini 4 Neon, Gemini 3.8 Flash",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.92,
                                    "reset_time": "2026-12-05T15:43:03Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.94,
                                    "reset_time": "2026-11-29T13:06:41Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "description": "Models within this group: Claude Opus 5.5, GPT-OSS 120B",
                            "buckets": [
                                {
                                    "id": "3p-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                },
                                {
                                    "id": "3p-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        });
        let agent_id = AgentId::parse("antigravity").unwrap();
        let mut snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "cli_command", None);
        parse_antigravity_cli_quota_payload(&payload, &mut snapshot);

        assert_eq!(snapshot.windows.len(), 4);
        assert_eq!(snapshot.windows[0].label, "Gemini · 5h");
        assert!((snapshot.windows[0].effective_remaining_percent().unwrap() - 94.0).abs() < 0.01);
        assert!(snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(snapshot.windows[1].label, "Gemini · 7d");
        assert!((snapshot.windows[1].effective_remaining_percent().unwrap() - 92.0).abs() < 0.01);
        assert_eq!(snapshot.windows[2].label, "Claude & GPT · 5h");
        assert_eq!(snapshot.windows[2].resets_at_ms, None);
        assert_eq!(snapshot.windows[3].label, "Claude & GPT · 7d");
        assert_eq!(snapshot.windows[3].resets_at_ms, None);
        assert_eq!(snapshot.details.len(), 2);

        let tsv_payload = serde_json::json!({
            "response": "Gemini Models\tFive Hour Limit Remaining\t88%\t2026-11-29T13:06:41Z\nClaude and GPT models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z\n"
        });
        let mut tsv_snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "cli_command", None);
        parse_antigravity_cli_quota_payload(&tsv_payload, &mut tsv_snapshot);
        assert_eq!(tsv_snapshot.windows.len(), 2);
        assert_eq!(tsv_snapshot.windows[0].label, "Gemini · 5h");
        assert_eq!(
            tsv_snapshot.windows[0].effective_remaining_percent(),
            Some(88.0)
        );
        assert!(tsv_snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(tsv_snapshot.windows[1].label, "Claude & GPT · 7d");
        assert_eq!(tsv_snapshot.windows[1].resets_at_ms, None);
    }

    #[test]
    fn parses_copilot_internal_user_quota_snapshots() {
        let payload = serde_json::json!({
            "copilot_plan": "pro",
            "quota_reset_date_utc": "2026-12-01T00:00:00Z",
            "quota_snapshots": {
                "premium_interactions": {
                    "entitlement": 300,
                    "remaining": 210,
                    "percent_remaining": 70.0,
                    "unlimited": false,
                    "overage_count": 0
                },
                "chat": {
                    "unlimited": true
                }
            }
        });
        let agent_id = AgentId::parse("copilot").unwrap();
        let mut snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "oauth_api", None);
        parse_copilot_user_payload(&payload, &mut snapshot);

        assert_eq!(snapshot.plan_label.as_deref(), Some("Copilot Pro"));
        assert_eq!(snapshot.windows.len(), 2);
        assert_eq!(
            snapshot.windows[0].effective_remaining_percent(),
            Some(70.0)
        );
        assert!(snapshot.windows[1].unlimited);
    }

    #[test]
    fn parses_zcode_and_kimi_and_deepseek_and_hermes_payloads() {
        let zcode_payload = serde_json::json!({
            "data": {
                "level": "coding_pro",
                "limits": [
                    {
                        "type": "TOKENS_LIMIT",
                        "unit": 3,
                        "number": 5,
                        "percentage": 38,
                        "nextResetTime": 1795970000000i64
                    }
                ]
            }
        });
        let mut zcode = empty_snapshot(
            &AgentId::parse("zcode").unwrap(),
            AgentQuotaStatus::Available,
            "oauth_api",
            None,
        );
        parse_zcode_quota_payload(&zcode_payload, &mut zcode);
        assert_eq!(zcode.windows.len(), 1);
        assert_eq!(zcode.windows[0].label, "5h token window");
        assert_eq!(zcode.windows[0].effective_used_percent(), Some(38.0));

        let kimi_payload = serde_json::json!({
            "user": { "email": "dev@example.com", "membership": { "level": "LEVEL_MODERATO" } },
            "usage": { "limit": "100", "used": "22", "remaining": "78", "resetTime": "2026-12-01T00:00:00Z" },
            "limits": [
                { "window": { "duration": 5, "timeUnit": "TIME_UNIT_HOUR" }, "detail": { "limit": "50", "used": "10", "remaining": "40" } }
            ]
        });
        let mut kimi = empty_snapshot(
            &AgentId::parse("kimi").unwrap(),
            AgentQuotaStatus::Available,
            "oauth_api",
            None,
        );
        parse_kimi_usage_payload(&kimi_payload, &mut kimi);
        assert_eq!(kimi.plan_label.as_deref(), Some("Moderato"));
        assert_eq!(kimi.windows.len(), 2);
        assert_eq!(kimi.windows[1].label, "5h window");

        let ds_payload = serde_json::json!({
            "is_available": true,
            "balance_infos": [{
                "currency": "CNY",
                "total_balance": "42.80",
                "granted_balance": "10.00",
                "topped_up_balance": "32.80"
            }]
        });
        let mut ds = empty_snapshot(
            &AgentId::parse("deepseek-harness").unwrap(),
            AgentQuotaStatus::Available,
            "balance_api",
            None,
        );
        parse_deepseek_balance_payload(&ds_payload, &mut ds);
        assert_eq!(ds.balances.len(), 1);
        assert!((ds.balances[0].total - 42.8).abs() < 0.01);

        let hermes_payload = serde_json::json!({
            "active_provider": "openai",
            "credential_pool": {
                "openai": [
                    { "label": "work", "last_status": "ok", "request_count": 14 },
                    { "label": "backup", "last_status": "rate_limited", "request_count": 3 }
                ]
            }
        });
        let mut hermes = empty_snapshot(
            &AgentId::parse("hermes").unwrap(),
            AgentQuotaStatus::Unauthenticated,
            "local_state",
            None,
        );
        parse_hermes_auth_payload(&hermes_payload, &mut hermes);
        assert_eq!(hermes.status, AgentQuotaStatus::Available);
        assert_eq!(hermes.windows.len(), 1);
        assert_eq!(hermes.windows[0].effective_remaining_percent(), Some(50.0));
    }
}
