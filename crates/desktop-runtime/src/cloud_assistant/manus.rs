//! First-party built-in Cloud Assistant connector for Manus Open API v2
//! (`builtin:manus`, `https://api.manus.ai/v2/`).
//!
//! Security & reliability guarantees:
//! - Authenticated API requests disable HTTP redirects (`redirect::Policy::none()`)
//!   so `x-manus-api-key` never leaks to an alternate host.
//! - Attachment downloads use a separate unauthenticated client enforcing `https:`,
//!   resolved public IP validation (anti-SSRF), max 5 manual redirects, 60s timeout,
//!   and a 20 MiB streaming ceiling.
//! - Subtask listing is cached (6s) and capped to 4 changed subtask reads per poll
//!   to stay well within Manus's 100 reads/min tier.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::net::lookup_host;
use url::Url;
use vibex_bot::{is_public_ip, validate_public_https_url};
use vibex_core::{
    CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES, CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
    CloudAssistantApprovalOption, CloudAssistantApprovalOptionKind, CloudAssistantAuthKind,
    CloudAssistantCapabilities, CloudAssistantConnectorId, CloudAssistantConnectorSummary,
    CloudAssistantPollProfile, CloudAssistantSubtask, CloudAssistantSubtaskStatus,
    CloudAssistantSubtaskStep,
};

use super::{
    CloudApprovalDecision, CloudAssistantConnector, CloudAttachment, CloudConnectorContext,
    CloudConnectorError, CloudConversationRead, CloudNormalizedMessage, CloudNormalizedMessageKind,
    CloudOutboundMessage, CloudPendingApproval, CloudRemoteAccountInfo, CloudRemoteConversation,
    CloudSendReceipt,
};

pub const MANUS_API_BASE_URL: &str = "https://api.manus.ai";
pub const MANUS_HOME_URL: &str = "https://manus.im/app";
pub const MANUS_API_KEY_HELP_URL: &str = "https://manus.im/app#settings/developers";

const MANUS_MAIN_TASK_ID: &str = "agent-default-main_task";
const MANUS_DEFAULT_AGENT_ID: &str = "agent-default";
const API_TIMEOUT: Duration = Duration::from_secs(30);
const FILE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_FILE_REDIRECTS: usize = 5;
const SUBTASKS_CACHE_TTL: Duration = Duration::from_secs(6);
const SUBTASKS_LIMIT: usize = 20;
const SUBTASK_READS_PER_POLL: usize = 4;
const SUBTASK_EVENTS_LIMIT: usize = 60;
const SUBTASK_MAX_STEPS: usize = 12;
const SUBTASK_STEP_MAX_CHARS: usize = 400;

/// Confirmation event types that take a clean binary `accept: bool` payload.
const BINARY_CONFIRM_TYPES: &[&str] = &[
    "gmailSendAction",
    "outlookSendMailsAction",
    "googleCalendarCreate",
    "googleCalendarUpdate",
    "googleCalendarDelete",
    "outlookCalendarCreate",
    "outlookCalendarUpdate",
    "outlookCalendarDelete",
    "terminalExecute",
    "shopifyAction",
    "videoGenerateApprovalRequest",
    "deployAction",
    "webdevRunAction",
    "mapreduceAction",
];

/// Confirmation event types that require the vendor's native web UI.
const EXTERNAL_APP_ONLY_TYPES: &[&str] = &[
    "webdevRequestSecrets",
    "metaMarketingAction",
    "needConnectMyBrowser",
    "selfConfigSaveAction",
    "addonInteraction",
];

struct CachedSubtasks {
    fetched_at: Instant,
    tasks: Vec<Value>,
}

struct CachedSubtaskSteps {
    state_fingerprint: String,
    steps: Vec<CloudAssistantSubtaskStep>,
}

pub struct ManusConnector {
    connector_id: CloudAssistantConnectorId,
    base_url: String,
    allow_test_insecure_files: bool,
    api_client: reqwest::Client,
    file_client: reqwest::Client,
    agents_by_conv: Mutex<HashMap<String, String>>,
    subtasks_cache: Mutex<HashMap<String, CachedSubtasks>>,
    subtask_steps: Mutex<HashMap<String, CachedSubtaskSteps>>,
}

impl ManusConnector {
    pub fn new() -> Self {
        Self::build(MANUS_API_BASE_URL.to_string(), false)
    }

    /// Constructs a connector targeting a local test mock server.
    #[cfg(test)]
    pub fn for_test_server(base_url: impl Into<String>, allow_test_insecure_files: bool) -> Self {
        Self::build(base_url.into(), allow_test_insecure_files)
    }

    fn build(base_url: String, allow_test_insecure_files: bool) -> Self {
        let api_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(API_TIMEOUT)
            .build()
            .expect("manus api reqwest client");
        let file_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(FILE_TIMEOUT)
            .build()
            .expect("manus file reqwest client");
        Self {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            base_url: base_url.trim_end_matches('/').to_string(),
            allow_test_insecure_files,
            api_client,
            file_client,
            agents_by_conv: Mutex::new(HashMap::new()),
            subtasks_cache: Mutex::new(HashMap::new()),
            subtask_steps: Mutex::new(HashMap::new()),
        }
    }

    fn api_key(ctx: &CloudConnectorContext) -> Result<&str, CloudConnectorError> {
        ctx.api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| CloudConnectorError::SignedOut("No Manus API key is saved".to_string()))
    }

    fn map_task_id(conversation_id: &str) -> &str {
        if conversation_id == CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID {
            MANUS_MAIN_TASK_ID
        } else {
            conversation_id
        }
    }

    async fn api_get(
        &self,
        ctx: &CloudConnectorContext,
        method: &str,
        query: &[(&str, String)],
    ) -> Result<Value, CloudConnectorError> {
        let key = Self::api_key(ctx)?;
        let mut url = Url::parse(&format!("{}/v2/{method}", self.base_url))
            .map_err(|e| CloudConnectorError::Unreachable(format!("invalid API URL: {e}")))?;
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in query {
                pairs.append_pair(k, v);
            }
        }
        let resp = self
            .api_client
            .get(url)
            .header("x-manus-api-key", key)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|e| CloudConnectorError::Unreachable(e.to_string()))?;
        parse_manus_response(resp).await
    }

    async fn api_post(
        &self,
        ctx: &CloudConnectorContext,
        method: &str,
        body: &Value,
        ambiguous_is_unknown_outcome: bool,
    ) -> Result<Value, CloudConnectorError> {
        let key = Self::api_key(ctx)?;
        let url = format!("{}/v2/{method}", self.base_url);
        let resp = self
            .api_client
            .post(url)
            .header("x-manus-api-key", key)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(body)
            .send()
            .await
            .map_err(|e| {
                if ambiguous_is_unknown_outcome {
                    CloudConnectorError::UnknownOutcome(e.to_string())
                } else {
                    CloudConnectorError::Unreachable(e.to_string())
                }
            })?;
        match parse_manus_response(resp).await {
            Err(CloudConnectorError::Unreachable(msg)) if ambiguous_is_unknown_outcome => {
                Err(CloudConnectorError::UnknownOutcome(msg))
            }
            other => other,
        }
    }

    async fn resolve_main_task_id(
        &self,
        ctx: &CloudConnectorContext,
        agents: &[Value],
    ) -> Option<String> {
        if let Ok(detail) = self
            .api_get(
                ctx,
                "task.detail",
                &[("task_id", MANUS_MAIN_TASK_ID.to_string())],
            )
            .await
            && let Some(id) = detail
                .get("task")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        {
            return Some(id.to_string());
        }
        agents
            .first()
            .and_then(|a| a.get("task_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string)
    }

    async fn fetch_subtasks_for_conversation(
        &self,
        ctx: &CloudConnectorContext,
        conversation_id: &str,
        oldest_message_at_ms: Option<i64>,
    ) -> Vec<CloudNormalizedMessage> {
        let Some(from_ms) = oldest_message_at_ms else {
            return Vec::new();
        };
        let agent_id = {
            let guard = self
                .agents_by_conv
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard.get(conversation_id).cloned().or_else(|| {
                (conversation_id == CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID)
                    .then(|| MANUS_DEFAULT_AGENT_ID.to_string())
            })
        };
        let Some(agent_id) = agent_id else {
            return Vec::new();
        };

        let cached_tasks = {
            let guard = self
                .subtasks_cache
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            guard.get(&agent_id).and_then(|entry| {
                (entry.fetched_at.elapsed() < SUBTASKS_CACHE_TTL).then(|| entry.tasks.clone())
            })
        };

        let raw_tasks = match cached_tasks {
            Some(tasks) => tasks,
            None => {
                let fetched = self
                    .api_get(
                        ctx,
                        "task.list",
                        &[
                            ("scope", "agent_subtask".to_string()),
                            ("agent_id", agent_id.clone()),
                            ("limit", SUBTASKS_LIMIT.to_string()),
                        ],
                    )
                    .await
                    .ok()
                    .and_then(|val| val.get("data").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                let mut guard = self
                    .subtasks_cache
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                guard.insert(
                    agent_id,
                    CachedSubtasks {
                        fetched_at: Instant::now(),
                        tasks: fetched.clone(),
                    },
                );
                fetched
            }
        };

        let relevant: Vec<Value> = raw_tasks
            .into_iter()
            .filter(|task| {
                let status = task.get("status").and_then(Value::as_str).unwrap_or("");
                let created = parse_timestamp_ms(task.get("created_at"));
                task.get("id").and_then(Value::as_str).is_some()
                    && created.is_some_and(|at| at >= from_ms)
                    && status != "deleted"
            })
            .collect();

        // Refresh steps for up to 4 changed subtasks (newest first).
        let mut to_refresh: Vec<(String, String, i64)> = {
            let steps_guard = self.subtask_steps.lock().unwrap_or_else(|p| p.into_inner());
            relevant
                .iter()
                .filter_map(|task| {
                    let id = task.get("id").and_then(Value::as_str)?.to_string();
                    let status = task.get("status").and_then(Value::as_str).unwrap_or("");
                    let updated = parse_timestamp_ms(task.get("updated_at")).unwrap_or(0);
                    let fingerprint = format!("{status}:{updated}");
                    if steps_guard
                        .get(&id)
                        .is_some_and(|c| c.state_fingerprint == fingerprint)
                    {
                        return None;
                    }
                    let created = parse_timestamp_ms(task.get("created_at")).unwrap_or(0);
                    Some((id, fingerprint, created))
                })
                .collect()
        };
        to_refresh.sort_by_key(|(_, _, created)| std::cmp::Reverse(*created));
        to_refresh.truncate(SUBTASK_READS_PER_POLL);

        for (task_id, fingerprint, _) in to_refresh {
            if let Ok(resp) = self
                .api_get(
                    ctx,
                    "task.listMessages",
                    &[
                        ("task_id", task_id.clone()),
                        ("limit", SUBTASK_EVENTS_LIMIT.to_string()),
                        ("order", "desc".to_string()),
                        ("verbose", "true".to_string()),
                    ],
                )
                .await
            {
                let events = resp
                    .get("messages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let steps = extract_subtask_steps(&events);
                let mut steps_guard = self.subtask_steps.lock().unwrap_or_else(|p| p.into_inner());
                steps_guard.insert(
                    task_id,
                    CachedSubtaskSteps {
                        state_fingerprint: fingerprint,
                        steps,
                    },
                );
            }
        }

        let steps_guard = self.subtask_steps.lock().unwrap_or_else(|p| p.into_inner());
        relevant
            .into_iter()
            .filter_map(|task| {
                let id = task.get("id").and_then(Value::as_str)?;
                let title = task
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Subtask")
                    .to_string();
                let status = match task.get("status").and_then(Value::as_str).unwrap_or("") {
                    "error" | "failed" => CloudAssistantSubtaskStatus::Failed,
                    "stopped" | "completed" => CloudAssistantSubtaskStatus::Completed,
                    _ => CloudAssistantSubtaskStatus::InProgress,
                };
                let steps = steps_guard
                    .get(id)
                    .map(|c| c.steps.clone())
                    .unwrap_or_default();
                Some(CloudNormalizedMessage {
                    remote_message_id: format!("task:{id}"),
                    at_ms: parse_timestamp_ms(task.get("created_at")),
                    kind: CloudNormalizedMessageKind::Subtask(CloudAssistantSubtask {
                        title,
                        status,
                        updated_at_ms: parse_timestamp_ms(task.get("updated_at")),
                        steps,
                    }),
                })
            })
            .collect()
    }
}

impl Default for ManusConnector {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CloudAssistantConnector for ManusConnector {
    fn summary(&self) -> CloudAssistantConnectorSummary {
        CloudAssistantConnectorSummary {
            connector_id: self.connector_id.clone(),
            display_name: "Manus".to_string(),
            description:
                "Connect your Manus cloud assistant via Manus Open API v2 (conversations, subtasks, and approvals)."
                    .to_string(),
            description_locales: Default::default(),
            auth_kind: CloudAssistantAuthKind::ApiKey,
            capabilities: self.capabilities(),
            account_help_url: Some(MANUS_API_KEY_HELP_URL.to_string()),
            service_home_url: Some(MANUS_HOME_URL.to_string()),
            is_builtin: true,
            plugin_id: None,
            allowed_hosts: vec!["api.manus.ai".to_string()],
            oauth_connected: false,
            icon_data_uri: None,
            icon_light_data_uri: None,
            icon_dark_data_uri: None,
        }
    }

    fn capabilities(&self) -> CloudAssistantCapabilities {
        CloudAssistantCapabilities {
            list_conversations: true,
            create_conversation: false,
            image_input: true,
            attachment_download: true,
            approvals: true,
            cancel_turn: true,
            subtasks: true,
            asleep_check: false,
            live_status_stream: false,
        }
    }

    fn poll_profile(&self) -> CloudAssistantPollProfile {
        CloudAssistantPollProfile {
            turn_poll_ms: 2_000,
            idle_poll_ms: 45_000,
            long_turn_threshold_ms: 180_000,
        }
    }

    async fn verify_account(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<CloudRemoteAccountInfo, CloudConnectorError> {
        let body = self.api_get(ctx, "user.me", &[]).await?;
        let remote_id = body
            .get("user_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CloudConnectorError::Unreachable(
                    "Manus did not return a user_id for this API key".to_string(),
                )
            })?;
        Ok(CloudRemoteAccountInfo {
            remote_account_id: remote_id.to_string(),
            display_name: body
                .get("name")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            email: body
                .get("email")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        })
    }

    async fn list_conversations(
        &self,
        ctx: &CloudConnectorContext,
    ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError> {
        let body = self.api_get(ctx, "agent.list", &[]).await?;
        let agents = body
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let main_task_id = self.resolve_main_task_id(ctx, &agents).await;

        let mut raw_entries = Vec::new();
        {
            let mut map = self
                .agents_by_conv
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            for item in &agents {
                let Some(task_id) = item
                    .get("task_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                let Some(agent_id) = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                let is_main = main_task_id.as_deref() == Some(task_id);
                let conv_key = if is_main {
                    CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string()
                } else {
                    task_id.to_string()
                };
                map.insert(conv_key, agent_id.to_string());
                if is_main {
                    continue;
                }
                let title = item
                    .get("nickname")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("about").and_then(Value::as_str))
                    .unwrap_or("")
                    .trim()
                    .to_string();
                raw_entries.push((task_id.to_string(), title));
            }
        }

        let mut conversations = Vec::with_capacity(raw_entries.len());
        for (task_id, title) in raw_entries {
            let updated_at_ms = self
                .api_get(ctx, "task.detail", &[("task_id", task_id.clone())])
                .await
                .ok()
                .and_then(|resp| {
                    parse_timestamp_ms(resp.get("task").and_then(|t| t.get("updated_at")))
                });
            conversations.push(CloudRemoteConversation {
                remote_conversation_id: task_id,
                title,
                updated_at_ms,
            });
        }
        conversations.sort_by_key(|c| std::cmp::Reverse(c.updated_at_ms.unwrap_or(0)));
        Ok(conversations)
    }

    async fn read_conversation(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        limit: usize,
    ) -> Result<CloudConversationRead, CloudConnectorError> {
        let clamped_limit = limit.clamp(1, 200);
        let body = self
            .api_get(
                ctx,
                "task.listMessages",
                &[
                    (
                        "task_id",
                        Self::map_task_id(remote_conversation_id).to_string(),
                    ),
                    ("limit", clamped_limit.to_string()),
                    ("order", "desc".to_string()),
                    ("verbose", "true".to_string()),
                ],
            )
            .await?;
        let raw_events = body
            .get("messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut parsed = parse_manus_events(&raw_events);
        let oldest_at = parsed.messages.iter().find_map(|m| m.at_ms);
        let subtasks = self
            .fetch_subtasks_for_conversation(ctx, remote_conversation_id, oldest_at)
            .await;
        if !subtasks.is_empty() {
            parsed.messages.extend(subtasks);
            parsed.messages.sort_by_key(|m| m.at_ms.unwrap_or(0));
        }
        Ok(parsed)
    }

    async fn send_message(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: Option<&str>,
        payload: CloudOutboundMessage,
    ) -> Result<CloudSendReceipt, CloudConnectorError> {
        let target = remote_conversation_id.unwrap_or(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID);
        let mut parts: Vec<Value> = Vec::new();
        if !payload.text.trim().is_empty() {
            parts.push(json!({ "type": "text", "text": payload.text }));
        }
        for (idx, image) in payload.images.iter().enumerate() {
            if image.bytes.len() > CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES {
                return Err(CloudConnectorError::Refused(
                    "Image attachment exceeds 20 MiB limit".to_string(),
                ));
            }
            let ext = match image.mime_type.as_str() {
                "image/jpeg" => ".jpg",
                "image/webp" => ".webp",
                "image/gif" => ".gif",
                _ => ".png",
            };
            let encoded = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
            parts.push(json!({
                "type": "file",
                "file_data": format!("data:{};base64,{encoded}", image.mime_type),
                "filename": format!("image-{}{ext}", idx + 1),
                "mime_type": image.mime_type,
            }));
        }
        let content = if payload.images.is_empty() {
            Value::String(payload.text)
        } else {
            Value::Array(parts)
        };
        let body = json!({
            "task_id": Self::map_task_id(target),
            "message": { "content": content },
        });
        let _ = self.api_post(ctx, "task.sendMessage", &body, true).await?;
        Ok(CloudSendReceipt {
            remote_conversation_id: target.to_string(),
            remote_message_id: None,
            client_ref: payload.client_ref,
        })
    }

    async fn cancel_turn(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
    ) -> Result<(), CloudConnectorError> {
        let body = json!({ "task_id": Self::map_task_id(remote_conversation_id) });
        let _ = self.api_post(ctx, "task.stop", &body, false).await?;
        Ok(())
    }

    async fn resolve_approval(
        &self,
        ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        remote_ask_id: &str,
        remote_ask_kind: &str,
        decision: CloudApprovalDecision,
    ) -> Result<(), CloudConnectorError> {
        let accept = decision.option_id == "allow_once" || decision.option_id == "allow_always";
        let input = if remote_ask_kind == "apiHighCreditNotice" {
            json!({ "action": if accept { "accept" } else { "reject" } })
        } else {
            json!({ "accept": accept })
        };
        let body = json!({
            "task_id": Self::map_task_id(remote_conversation_id),
            "event_id": remote_ask_id,
            "input": input,
        });
        let _ = self
            .api_post(ctx, "task.confirmAction", &body, false)
            .await?;
        Ok(())
    }

    async fn fetch_attachment(
        &self,
        _ctx: &CloudConnectorContext,
        source: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, CloudConnectorError> {
        let limit = max_bytes.min(CLOUD_ASSISTANT_MAX_ATTACHMENT_BYTES);
        let mut current =
            validate_and_parse_download_url(source, None, self.allow_test_insecure_files).await?;

        for hops in 0..=MAX_FILE_REDIRECTS {
            let resp = self
                .file_client
                .get(current.clone())
                .send()
                .await
                .map_err(|e| CloudConnectorError::Unreachable(e.to_string()))?;

            if resp.status().is_redirection() {
                if hops >= MAX_FILE_REDIRECTS {
                    return Err(CloudConnectorError::Refused(
                        "Too many redirects while downloading attachment".to_string(),
                    ));
                }
                let Some(location) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                else {
                    return Err(CloudConnectorError::Refused(
                        "Redirect response missing Location header".to_string(),
                    ));
                };
                current = validate_and_parse_download_url(
                    location,
                    Some(&current),
                    self.allow_test_insecure_files,
                )
                .await?;
                continue;
            }

            if !resp.status().is_success() {
                return Err(CloudConnectorError::NotFound(format!(
                    "Attachment download failed with HTTP {}",
                    resp.status().as_u16()
                )));
            }

            if let Some(announced) = resp.content_length()
                && announced > limit as u64
            {
                return Err(CloudConnectorError::Refused(
                    "Attachment exceeds size limit".to_string(),
                ));
            }

            let mut out = Vec::new();
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let bytes = chunk.map_err(|e| CloudConnectorError::Unreachable(e.to_string()))?;
                if out.len().saturating_add(bytes.len()) > limit {
                    return Err(CloudConnectorError::Refused(
                        "Attachment exceeds size limit".to_string(),
                    ));
                }
                out.extend_from_slice(&bytes);
            }
            return Ok(out);
        }

        Err(CloudConnectorError::Refused(
            "Too many redirects while downloading attachment".to_string(),
        ))
    }
}

async fn validate_and_parse_download_url(
    raw: &str,
    base: Option<&Url>,
    allow_test_insecure: bool,
) -> Result<Url, CloudConnectorError> {
    let parsed = match base {
        Some(base_url) => base_url.join(raw),
        None => Url::parse(raw),
    }
    .map_err(|_| CloudConnectorError::SsrfBlocked("Invalid attachment URL".to_string()))?;

    if allow_test_insecure {
        return Ok(parsed);
    }

    validate_public_https_url(parsed.as_str())
        .map_err(|e| CloudConnectorError::SsrfBlocked(e.message))?;

    let host = parsed
        .host_str()
        .ok_or_else(|| CloudConnectorError::SsrfBlocked("Missing attachment host".to_string()))?;
    let port = parsed.port_or_known_default().unwrap_or(443);
    let addrs = lookup_host((host, port))
        .await
        .map_err(|e| CloudConnectorError::Unreachable(format!("DNS lookup failed: {e}")))?;
    let mut saw_any = false;
    for addr in addrs {
        saw_any = true;
        if !is_public_ip(addr.ip()) {
            return Err(CloudConnectorError::SsrfBlocked(
                "Attachment host resolved to a non-public IP address".to_string(),
            ));
        }
    }
    if !saw_any {
        return Err(CloudConnectorError::SsrfBlocked(
            "Attachment host did not resolve to any address".to_string(),
        ));
    }
    Ok(parsed)
}

async fn parse_manus_response(resp: reqwest::Response) -> Result<Value, CloudConnectorError> {
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() && body.get("ok").and_then(Value::as_bool) != Some(false) {
        return Ok(body);
    }
    let err_obj = body.get("error");
    let code = err_obj
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let message = err_obj
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Manus answered with HTTP {}", status.as_u16()));

    if code == "unauthenticated"
        || code == "permission_denied"
        || status == reqwest::StatusCode::UNAUTHORIZED
        || status == reqwest::StatusCode::FORBIDDEN
    {
        return Err(CloudConnectorError::SignedOut(message));
    }
    if code == "rate_limited" || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(CloudConnectorError::RateLimited(message));
    }
    if code == "not_found" || status == reqwest::StatusCode::NOT_FOUND {
        return Err(CloudConnectorError::NotFound(message));
    }
    if code == "internal" || code == "unavailable" || status.is_server_error() {
        return Err(CloudConnectorError::Unreachable(message));
    }
    Err(CloudConnectorError::Refused(message))
}

fn parse_timestamp_ms(value: Option<&Value>) -> Option<i64> {
    let val = value?;
    if let Some(num) = val.as_i64() {
        if num <= 0 {
            return None;
        }
        return Some(if num < 100_000_000_000 {
            num.saturating_mul(1_000)
        } else {
            num
        });
    }
    if let Some(f) = val.as_f64()
        && f.is_finite()
        && f > 0.0
    {
        let n = if f < 1e11 { f * 1000.0 } else { f };
        return Some(n.round() as i64);
    }
    let s = val.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(num) = s.parse::<f64>()
        && num.is_finite()
        && num > 0.0
    {
        let n = if num < 1e11 { num * 1000.0 } else { num };
        return Some(n.round() as i64);
    }
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn extract_content_text(content: Option<&Value>) -> String {
    let Some(val) = content else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|part| {
                    (part.get("type").and_then(Value::as_str) == Some("text"))
                        .then(|| part.get("text").and_then(Value::as_str))
                        .flatten()
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn extract_attachments(value: Option<&Value>) -> Vec<CloudAttachment> {
    value
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|item| {
                    let name = item
                        .get("filename")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("file_name").and_then(Value::as_str))
                        .unwrap_or("file")
                        .to_string();
                    let mime_type = item
                        .get("content_type")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                        .unwrap_or_else(|| {
                            if item.get("type").and_then(Value::as_str) == Some("image") {
                                "image/png".to_string()
                            } else {
                                "application/octet-stream".to_string()
                            }
                        });
                    let source = item
                        .get("url")
                        .and_then(Value::as_str)
                        .map(ToString::to_string);
                    CloudAttachment {
                        name,
                        mime_type,
                        source,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn schema_takes_boolean_accept(schema: Option<&Value>) -> bool {
    let Some(obj) = schema.and_then(Value::as_object) else {
        return false;
    };
    let accept_is_bool = obj
        .get("properties")
        .and_then(|p| p.get("accept"))
        .and_then(|a| a.get("type"))
        .and_then(Value::as_str)
        == Some("boolean");
    if !accept_is_bool {
        return false;
    }
    match obj.get("required").and_then(Value::as_array) {
        Some(req) => req.iter().all(|v| v.as_str() == Some("accept")),
        None => true,
    }
}

fn extract_approval_from_status(detail: &Value) -> Option<CloudPendingApproval> {
    let ask_id = detail
        .get("waiting_for_event_id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    let ask_type = detail
        .get("waiting_for_event_type")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())?;
    // Plain follow-up questions are answered by the next chat message, not a confirmation card.
    if ask_type == "messageAskUser" || ask_type == "cascadeAskUser" {
        return None;
    }
    let is_binary = BINARY_CONFIRM_TYPES.contains(&ask_type)
        || ask_type == "apiHighCreditNotice"
        || (!EXTERNAL_APP_ONLY_TYPES.contains(&ask_type)
            && schema_takes_boolean_accept(detail.get("confirm_input_schema")));
    let options = if is_binary {
        vec![
            CloudAssistantApprovalOption {
                id: "allow_once".to_string(),
                label: None,
                kind: CloudAssistantApprovalOptionKind::AllowOnce,
            },
            CloudAssistantApprovalOption {
                id: "reject_once".to_string(),
                label: None,
                kind: CloudAssistantApprovalOptionKind::RejectOnce,
            },
        ]
    } else {
        Vec::new()
    };
    let title = detail
        .get("waiting_description")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(ask_type)
        .to_string();
    let external_url = options.is_empty().then(|| MANUS_HOME_URL.to_string());
    Some(CloudPendingApproval {
        remote_ask_id: ask_id.to_string(),
        remote_ask_kind: ask_type.to_string(),
        title,
        detail: String::new(),
        options,
        external_url,
    })
}

pub(crate) fn parse_manus_events(raw_events: &[Value]) -> CloudConversationRead {
    let mut indexed: Vec<(usize, i64, &Value)> = raw_events
        .iter()
        .enumerate()
        .map(|(idx, ev)| {
            (
                idx,
                parse_timestamp_ms(ev.get("timestamp")).unwrap_or(0),
                ev,
            )
        })
        .collect();
    indexed.sort_by_key(|(idx, at, _)| (*at, *idx));

    let mut messages = Vec::new();
    let mut working: Option<bool> = None;
    let mut pending_ask: Option<CloudPendingApproval> = None;
    let mut answered = true;

    for (_, _, event) in indexed {
        let Some(id) = event
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let Some(event_type) = event.get("type").and_then(Value::as_str) else {
            continue;
        };
        let at_ms = parse_timestamp_ms(event.get("timestamp"));
        let body = event.get(event_type).unwrap_or(&Value::Null);

        match event_type {
            "user_message" => {
                let text = extract_content_text(body.get("content"));
                let attachments = extract_attachments(body.get("attachments"));
                if !text.trim().is_empty() || !attachments.is_empty() {
                    messages.push(CloudNormalizedMessage {
                        remote_message_id: id.to_string(),
                        at_ms,
                        kind: CloudNormalizedMessageKind::User {
                            text,
                            attachments,
                            client_ref: None,
                        },
                    });
                }
                working = Some(true);
                answered = false;
                pending_ask = None;
            }
            "assistant_message" => {
                let attachments = extract_attachments(body.get("attachments"));
                let mut text = extract_content_text(body.get("content")).trim().to_string();
                if let Some(opts) = body
                    .get("question_expectation")
                    .and_then(|q| q.get("options"))
                    .and_then(Value::as_array)
                {
                    let bullet_lines: Vec<String> = opts
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|o| format!("- {o}"))
                        .collect();
                    if !bullet_lines.is_empty() {
                        if !text.is_empty() {
                            text.push_str("\n\n");
                        }
                        text.push_str(&bullet_lines.join("\n"));
                    }
                }
                let proactive = answered
                    && body.get("delivery_kind").and_then(Value::as_str) != Some("progress");
                if !text.is_empty() || !attachments.is_empty() {
                    messages.push(CloudNormalizedMessage {
                        remote_message_id: id.to_string(),
                        at_ms,
                        kind: CloudNormalizedMessageKind::Assistant {
                            text,
                            attachments,
                            streaming: false,
                            proactive,
                        },
                    });
                }
            }
            "error_message" => {
                let text = extract_content_text(body.get("content"));
                if !text.trim().is_empty() {
                    messages.push(CloudNormalizedMessage {
                        remote_message_id: id.to_string(),
                        at_ms,
                        kind: CloudNormalizedMessageKind::Error { text },
                    });
                }
            }
            "user_stop" => {
                working = Some(false);
                answered = true;
                pending_ask = None;
            }
            "status_update" => {
                let status = body
                    .get("agent_status")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                working = Some(status == "running");
                pending_ask = None;
                if status == "waiting" {
                    if let Some(detail) = body.get("status_detail")
                        && let Some(ask) = extract_approval_from_status(detail)
                    {
                        pending_ask = Some(ask);
                        // Waiting on user confirmation keeps the turn alive.
                        working = Some(true);
                    }
                } else if status == "stopped" || status == "error" {
                    answered = true;
                }
            }
            "explanation" => {
                let text = extract_content_text(body.get("content")).trim().to_string();
                if !text.is_empty() {
                    messages.push(CloudNormalizedMessage {
                        remote_message_id: id.to_string(),
                        at_ms,
                        kind: CloudNormalizedMessageKind::Thought { text },
                    });
                }
            }
            "tool_used" => {
                let title = body
                    .get("brief")
                    .and_then(Value::as_str)
                    .or_else(|| body.get("tool").and_then(Value::as_str))
                    .unwrap_or("")
                    .trim();
                if !title.is_empty() {
                    let step_id = body
                        .get("action_id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(id);
                    let status = match body.get("status").and_then(Value::as_str).unwrap_or("") {
                        "error" | "rollback" => CloudAssistantSubtaskStatus::Failed,
                        "pending_confirmation" => CloudAssistantSubtaskStatus::InProgress,
                        _ => CloudAssistantSubtaskStatus::Completed,
                    };
                    messages.push(CloudNormalizedMessage {
                        remote_message_id: step_id.to_string(),
                        at_ms,
                        kind: CloudNormalizedMessageKind::Step {
                            title: title.to_string(),
                            detail: body
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            status,
                        },
                    });
                }
            }
            _ => {}
        }
    }

    CloudConversationRead {
        title: None,
        messages,
        working,
        approvals: pending_ask.into_iter().collect(),
    }
}

fn extract_subtask_steps(raw_events: &[Value]) -> Vec<CloudAssistantSubtaskStep> {
    let parsed = parse_manus_events(raw_events);
    let mut entries: Vec<(Option<i64>, String)> = parsed
        .messages
        .iter()
        .filter_map(|m| match &m.kind {
            CloudNormalizedMessageKind::Assistant { text, .. }
            | CloudNormalizedMessageKind::Error { text } => Some((m.at_ms, text.clone())),
            _ => None,
        })
        .collect();
    if entries.is_empty() {
        entries = parsed
            .messages
            .iter()
            .filter_map(|m| match &m.kind {
                CloudNormalizedMessageKind::Step { title, .. } => Some((m.at_ms, title.clone())),
                _ => None,
            })
            .collect();
    }
    let cleaned: Vec<CloudAssistantSubtaskStep> = entries
        .into_iter()
        .filter_map(|(at_ms, raw)| {
            let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if collapsed.is_empty() {
                return None;
            }
            let text = if collapsed.chars().count() > SUBTASK_STEP_MAX_CHARS {
                let prefix: String = collapsed.chars().take(SUBTASK_STEP_MAX_CHARS).collect();
                format!("{prefix}…")
            } else {
                collapsed
            };
            Some(CloudAssistantSubtaskStep { at_ms, text })
        })
        .collect();
    if cleaned.len() > SUBTASK_MAX_STEPS {
        cleaned[cleaned.len() - SUBTASK_MAX_STEPS..].to_vec()
    } else {
        cleaned
    }
}
