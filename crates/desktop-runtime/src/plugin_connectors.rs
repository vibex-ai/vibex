//! Authority-side event-driven plugin connector engine (P2-1 & P2-2):
//!
//! - **Inbound Webhooks** (`ingest_plugin_webhook`): verifies HMAC-SHA256,
//!   Bearer token, or static header secrets held in Keychain, enforces bounded
//!   payload size (2 MiB) & delivery ID idempotency deduplication, and
//!   dispatches verified events to the plugin's declared `handler_tool` via
//!   [`PluginAgentToolRuntime`].
//! - **Scheduled Polling** (`poll_plugin_schedules_once`): integrates with
//!   `DesktopRuntime`'s `ScheduledTaskRunner` cadence to tick enabled plugins'
//!   `contributes.schedules` entries (`interval_secs >= 60`) with per-schedule
//!   exponential failure backoff and bounded tool execution timeouts.
//! - **Runtime Lifecycle Hooks** (`dispatch_runtime_plugin_hooks`): evaluates
//!   declarative `contributes.hooks` rules on authority-level events such as
//!   `agent.turn.completed`, `workspace.file.saved`, and `git.committed`,
//!   invoking declared `tool_name` handlers consistently across Desktop and
//!   headless `vibex-server`.
//! - **Plugin IM Transport Bridge** (`RuntimePluginImTransport`): implements
//!   [`vibex_im_channel::PluginImTransport`] so connector plugins declaring
//!   `contributes.imChannels` run inside `ImChannelService`.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use vibex_config_switch::{PluginConfigService, canonical_plugin_tool_name};
use vibex_core::{
    PLUGIN_MIN_SCHEDULE_INTERVAL_SECS, PLUGIN_WEBHOOK_MAX_BODY_BYTES, PluginHookRule, PluginId,
    PluginLifecycleState, PluginWebhookAuthKind, PluginWebhookIngestRequest,
    PluginWebhookIngestResponse, VibexError, VibexResult, is_safe_plugin_relative_path,
    unix_timestamp_ms,
};
use vibex_im_channel::PluginImTransport;

use crate::forge_webhook::hmac_sha256_hex;
use crate::vibex_use::{PluginAgentToolRuntime, VibexUseService};

const MAX_WEBHOOK_DEDUP_ENTRIES: usize = 2_048;
const MAX_SCHEDULE_BACKOFF_MS: i64 = 15 * 60_000;
const MAX_HOOK_FILE_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct WebhookDedupCache {
    seen: HashMap<String, i64>,
    order: VecDeque<String>,
}

impl WebhookDedupCache {
    fn check_and_record(&mut self, key: String, now_ms: i64) -> bool {
        if self.seen.contains_key(&key) {
            return true;
        }
        while self.order.len() >= MAX_WEBHOOK_DEDUP_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        self.seen.insert(key.clone(), now_ms);
        self.order.push_back(key);
        false
    }
}

fn webhook_dedup_cache() -> &'static Mutex<WebhookDedupCache> {
    static CACHE: OnceLock<Mutex<WebhookDedupCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(WebhookDedupCache::default()))
}

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn header_lookup<'a>(headers: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
        .filter(|s| !s.is_empty())
}

/// Verifies and dispatches an inbound plugin webhook delivery
/// (`POST /webhooks/plugins/<slug>/<hook_id>`).
pub async fn ingest_plugin_webhook(
    home_dir: &Path,
    db_path: &Path,
    vibex_use: &VibexUseService,
    req: PluginWebhookIngestRequest,
) -> VibexResult<PluginWebhookIngestResponse> {
    if req.body.len() > PLUGIN_WEBHOOK_MAX_BODY_BYTES {
        return Err(VibexError::validation(
            "plugin_webhook_payload_too_large",
            format!("webhook body exceeds {PLUGIN_WEBHOOK_MAX_BODY_BYTES} bytes"),
        ));
    }
    let svc = PluginConfigService::new(home_dir, db_path);
    let installed = svc.list_installed_plugins()?;
    let plugin = installed
        .plugins
        .into_iter()
        .find(|p| p.slug == req.plugin_slug && p.lifecycle_state == PluginLifecycleState::Enabled)
        .ok_or_else(|| {
            VibexError::validation(
                "plugin_webhook_not_found",
                format!("no enabled plugin with slug `{}`", req.plugin_slug),
            )
        })?;
    let webhook = plugin
        .manifest
        .contributes
        .webhooks
        .iter()
        .find(|w| w.id == req.hook_id)
        .ok_or_else(|| {
            VibexError::validation(
                "plugin_webhook_not_found",
                format!(
                    "plugin `{}` does not declare webhook `{}`",
                    plugin.plugin_id, req.hook_id
                ),
            )
        })?;

    let secret = svc
        .resolve_plugin_secret_plaintext(&plugin.plugin_id, &webhook.secret_setting)?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            VibexError::permission(
                "plugin_webhook_secret_missing",
                format!(
                    "webhook secret `{}` is not configured for plugin `{}`",
                    webhook.secret_setting, plugin.plugin_id
                ),
            )
        })?;

    // Constant-time authentication verification before inspecting payload.
    let sig_header_name = webhook
        .signature_header
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(match webhook.auth_kind {
            PluginWebhookAuthKind::HmacSha256 => "x-hub-signature-256",
            PluginWebhookAuthKind::BearerToken => "authorization",
            PluginWebhookAuthKind::StaticHeader => "x-webhook-token",
        });
    let provided = header_lookup(&req.headers, sig_header_name).ok_or_else(|| {
        VibexError::permission(
            "plugin_webhook_signature_missing",
            format!("missing required webhook auth header `{sig_header_name}`"),
        )
    })?;

    let verified = match webhook.auth_kind {
        PluginWebhookAuthKind::HmacSha256 => {
            let expected_hex = hmac_sha256_hex(secret.as_bytes(), &req.body);
            let provided_hex = provided
                .strip_prefix("sha256=")
                .or_else(|| provided.strip_prefix("SHA256="))
                .unwrap_or(provided)
                .to_ascii_lowercase();
            constant_time_eq_bytes(provided_hex.as_bytes(), expected_hex.as_bytes())
        }
        PluginWebhookAuthKind::BearerToken => {
            let expected = format!("Bearer {secret}");
            constant_time_eq_bytes(provided.as_bytes(), expected.as_bytes())
        }
        PluginWebhookAuthKind::StaticHeader => {
            constant_time_eq_bytes(provided.as_bytes(), secret.as_bytes())
        }
    };
    if !verified {
        return Err(VibexError::permission(
            "plugin_webhook_signature_invalid",
            "webhook signature verification failed",
        ));
    }

    let now_ms = unix_timestamp_ms();
    let delivery_id = webhook
        .delivery_id_header
        .as_deref()
        .and_then(|h| header_lookup(&req.headers, h))
        .map(str::to_owned);
    if let Some(ref did) = delivery_id {
        let dedup_key = format!("{}:{}:{did}", plugin.plugin_id.as_str(), webhook.id);
        let duplicate = webhook_dedup_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .check_and_record(dedup_key, now_ms);
        if duplicate {
            return Ok(PluginWebhookIngestResponse {
                accepted: true,
                duplicate: true,
                plugin_id: plugin.plugin_id,
                hook_id: webhook.id.clone(),
                delivery_id,
                handler_result: None,
            });
        }
    }

    let event_type = webhook
        .event_type_header
        .as_deref()
        .and_then(|h| header_lookup(&req.headers, h))
        .map(str::to_owned);
    let body_text = String::from_utf8_lossy(&req.body).into_owned();
    let parsed_json = serde_json::from_str::<Value>(&body_text).ok();

    // Strip authorization/signature headers before forwarding to sandboxed JS.
    let mut safe_headers = BTreeMap::new();
    for (k, v) in &req.headers {
        let lower = k.to_ascii_lowercase();
        if lower == "authorization"
            || lower == "cookie"
            || lower.eq_ignore_ascii_case(sig_header_name)
        {
            continue;
        }
        safe_headers.insert(lower, v.clone());
    }

    let event_payload = json!({
        "hookId": webhook.id,
        "deliveryId": delivery_id,
        "eventType": event_type,
        "headers": safe_headers,
        "bodyText": body_text,
        "json": parsed_json,
        "receivedAtMs": now_ms,
    });

    let handler_result = if let Some(handler_tool) = webhook
        .handler_tool
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(rt) = vibex_use.plugin_tool_runtime()
    {
        let full_tool_name = canonical_plugin_tool_name(&plugin.slug, handler_tool);
        rt.invoke_tool(&full_tool_name, event_payload).await?
    } else {
        None
    };

    Ok(PluginWebhookIngestResponse {
        accepted: true,
        duplicate: false,
        plugin_id: plugin.plugin_id,
        hook_id: webhook.id.clone(),
        delivery_id,
        handler_result,
    })
}

/// Mutable in-memory cadence & backoff tracker owned by the runtime scheduler
/// task for plugin-declared polling schedules (`contributes.schedules`).
#[derive(Default)]
pub struct PluginScheduleRuntimeState {
    last_run_ms: HashMap<(String, String), i64>,
    backoff_until_ms: HashMap<(String, String), i64>,
    consecutive_failures: HashMap<(String, String), u32>,
}

/// Summary of one plugin scheduled polling tick.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PluginScheduleTickReport {
    pub evaluated: usize,
    pub dispatched: usize,
    pub succeeded: usize,
    pub failed: usize,
}

/// Evaluates all enabled plugins' `contributes.schedules` once and invokes any
/// due schedule whose interval has elapsed via the attached
/// [`PluginAgentToolRuntime`].
pub async fn poll_plugin_schedules_once(
    home_dir: &Path,
    db_path: &Path,
    tool_runtime: &Arc<dyn PluginAgentToolRuntime>,
    state: &mut PluginScheduleRuntimeState,
    now_ms: i64,
) -> VibexResult<PluginScheduleTickReport> {
    let svc = PluginConfigService::new(home_dir, db_path);
    let installed = svc.list_installed_plugins()?;
    let mut report = PluginScheduleTickReport::default();

    for plugin in installed.plugins {
        if plugin.lifecycle_state != PluginLifecycleState::Enabled
            || plugin.manifest.contributes.schedules.is_empty()
        {
            continue;
        }
        for schedule in &plugin.manifest.contributes.schedules {
            report.evaluated += 1;
            let key = (plugin.plugin_id.as_str().to_owned(), schedule.id.clone());
            if let Some(&blocked_until) = state.backoff_until_ms.get(&key)
                && now_ms < blocked_until
            {
                continue;
            }
            let interval_ms = i64::try_from(
                schedule
                    .interval_secs
                    .max(PLUGIN_MIN_SCHEDULE_INTERVAL_SECS)
                    .saturating_mul(1_000),
            )
            .unwrap_or(60_000);
            let last = state.last_run_ms.get(&key).copied().unwrap_or(0);
            if now_ms.saturating_sub(last) < interval_ms {
                continue;
            }
            state.last_run_ms.insert(key.clone(), now_ms);
            report.dispatched += 1;

            let full_tool_name = canonical_plugin_tool_name(&plugin.slug, &schedule.tool_name);
            let tick_payload = json!({
                "scheduleId": schedule.id,
                "triggeredAtMs": now_ms,
                "arguments": schedule.arguments,
            });
            match tool_runtime
                .invoke_tool(&full_tool_name, tick_payload)
                .await
            {
                Ok(_) => {
                    report.succeeded += 1;
                    state.consecutive_failures.remove(&key);
                    state.backoff_until_ms.remove(&key);
                }
                Err(_) => {
                    report.failed += 1;
                    let fails = state
                        .consecutive_failures
                        .entry(key.clone())
                        .and_modify(|c| *c = c.saturating_add(1))
                        .or_insert(1);
                    let backoff_ms = (30_000i64 << (*fails).min(5)).min(MAX_SCHEDULE_BACKOFF_MS);
                    state
                        .backoff_until_ms
                        .insert(key, now_ms.saturating_add(backoff_ms));
                }
            }
        }
    }

    Ok(report)
}

fn hook_filter_matches(filter: Option<&Value>, payload: &Value) -> bool {
    let Some(Value::Object(filter_map)) = filter else {
        return true;
    };
    let Some(Value::Object(payload_map)) = Some(payload) else {
        return false;
    };
    filter_map
        .iter()
        .all(|(k, expected)| payload_map.get(k) == Some(expected))
}

fn load_runtime_plugin_hooks(install_dir: &Path, paths: &[String]) -> Vec<PluginHookRule> {
    let mut rules = Vec::new();
    for rel in paths {
        if !is_safe_plugin_relative_path(rel) || !rel.to_ascii_lowercase().ends_with(".json") {
            continue;
        }
        let candidate = install_dir.join(rel);
        let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_symlink()
            || !meta.file_type().is_file()
            || meta.len() > MAX_HOOK_FILE_BYTES as u64
        {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Ok(list) = serde_json::from_value::<Vec<PluginHookRule>>(parsed.clone()) {
            rules.extend(list);
        } else if let Some(arr) = parsed.get("hooks")
            && let Ok(list) = serde_json::from_value::<Vec<PluginHookRule>>(arr.clone())
        {
            rules.extend(list);
        } else if let Ok(single) = serde_json::from_value::<PluginHookRule>(parsed) {
            rules.push(single);
        }
    }
    rules
}

/// Evaluates authority-side declarative `contributes.hooks` rules for
/// lifecycle events (`agent.turn.completed`, `workspace.file.saved`,
/// `git.committed`, etc.) and invokes any matching rule's `tool_name` through
/// the attached [`PluginAgentToolRuntime`].
pub async fn dispatch_runtime_plugin_hooks(
    home_dir: &Path,
    db_path: &Path,
    vibex_use: &VibexUseService,
    event_name: &str,
    payload: Value,
) -> usize {
    let Some(rt) = vibex_use.plugin_tool_runtime() else {
        return 0;
    };
    let svc = PluginConfigService::new(home_dir, db_path);
    let Ok(installed) = svc.list_installed_plugins() else {
        return 0;
    };
    let mut invoked = 0usize;
    for plugin in installed.plugins {
        if plugin.lifecycle_state != PluginLifecycleState::Enabled
            || plugin.manifest.contributes.hooks.is_empty()
        {
            continue;
        }
        let Ok(Some(install_dir)) = svc.resolve_plugin_install_dir(&plugin.plugin_id) else {
            continue;
        };
        let rules = load_runtime_plugin_hooks(&install_dir, &plugin.manifest.contributes.hooks);
        for rule in rules {
            if rule.event != event_name || !hook_filter_matches(rule.filter.as_ref(), &payload) {
                continue;
            }
            if let Some(tool_name) = rule
                .tool_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let full_tool_name = canonical_plugin_tool_name(&plugin.slug, tool_name);
                let _ = rt
                    .invoke_tool(
                        &full_tool_name,
                        json!({
                            "event": event_name,
                            "payload": payload,
                        }),
                    )
                    .await;
                invoked += 1;
            }
        }
    }
    invoked
}

/// Bridges [`vibex_im_channel::PluginImTransport`] into `DesktopRuntime`'s
/// enabled plugin `contributes.imChannels` tools.
pub struct RuntimePluginImTransport {
    home_dir: PathBuf,
    db_path: PathBuf,
    vibex_use: Arc<VibexUseService>,
}

impl RuntimePluginImTransport {
    pub fn new(home_dir: PathBuf, db_path: PathBuf, vibex_use: Arc<VibexUseService>) -> Arc<Self> {
        Arc::new(Self {
            home_dir,
            db_path,
            vibex_use,
        })
    }
}

#[async_trait]
impl PluginImTransport for RuntimePluginImTransport {
    async fn invoke_channel_action(
        &self,
        plugin_id_str: &str,
        channel_id: &str,
        action: &str,
        payload: Value,
    ) -> Result<Value, String> {
        let plugin_id = PluginId::parse(plugin_id_str)
            .map_err(|e| format!("invalid plugin_id `{plugin_id_str}`: {}", e.message))?;
        let svc = PluginConfigService::new(&self.home_dir, &self.db_path);
        let detail = svc
            .get_plugin_detail(&plugin_id)
            .map_err(|e| format!("{}: {}", e.code, e.message))?;
        if detail.plugin.lifecycle_state != PluginLifecycleState::Enabled {
            return Err(format!("plugin `{plugin_id}` is not enabled"));
        }
        let channel = detail
            .plugin
            .manifest
            .contributes
            .im_channels
            .iter()
            .find(|c| c.id == channel_id)
            .ok_or_else(|| {
                format!("plugin `{plugin_id}` does not declare imChannel `{channel_id}`")
            })?;
        let raw_tool = match action {
            "probe" => channel
                .probe_tool
                .as_deref()
                .unwrap_or(channel.outbound_tool.as_str()),
            _ => channel.outbound_tool.as_str(),
        };
        let rt = self
            .vibex_use
            .plugin_tool_runtime()
            .ok_or_else(|| "plugin agent tool runtime is not attached".to_owned())?;
        let full_tool_name = canonical_plugin_tool_name(&detail.plugin.slug, raw_tool);
        rt.invoke_tool(
            &full_tool_name,
            json!({
                "action": action,
                "channelId": channel_id,
                "payload": payload,
            }),
        )
        .await
        .map_err(|e| format!("{}: {}", e.code, e.message))?
        .ok_or_else(|| format!("plugin IM tool `{full_tool_name}` was not found"))
    }
}
