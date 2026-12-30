//! End-to-end test of the Telegram channel against a fake Bot API.
//!
//! The fake server exercises the same HTTP contract as Telegram: long polling,
//! `sendMessage` buttons, callback acknowledgements, and `editMessageText` on a
//! resolved approval. No real bot token or network access is involved.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::{Path, State},
    response::IntoResponse,
    routing::{get, post},
};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};
use vibex_core::{
    AgentId, AgentMessageDeltaPayload, AgentMessagePayload, AgentMessagePhase,
    AgentNotificationIntent, AgentSession, AgentSessionRuntimeSelectionState, AgentSessionSafety,
    AgentSessionState, CreateAgentSessionRequest, FetchTimelineRequest, ImBindingSummary,
    ImChannelConfig, ImChannelDraft, ImPairingRequest, ImPrincipalStatus, ImRuntimeAgentChoice,
    ImRuntimeChoice, ImRuntimeOptions, ImRuntimeProviderChoice, PermissionActionDetail,
    PermissionRequest, PermissionRequestStatus, PermissionResolution, PermissionResponseKind,
    PermissionResponseOption, ProjectId, ProviderProfileId, ResolveElicitationRequest,
    ResolvePermissionRequest, RuntimeAuthSource, RuntimeModelSelection, SendAgentMessageRequest,
    SessionRuntimeSelection, SessionRuntimeSelectionStatus, SetDesiredAgentSessionRuntimeRequest,
    SystemNoticeLevel, SystemNoticePayload, TimelineErrorPayload, TimelineItem, TimelineItemId,
    TimelineLiveEvent, TimelinePage, TimelinePayload, TimelinePayloadDepth, TimelineRedactionState,
    TimelineSource, UserMessagePayload, VIBEX_USE_REACTION_CORRELATION_PREFIX, VibexResult,
    VibexSessionId, WorkspaceId, WorkspaceMode, unix_timestamp_ms,
};
use vibex_im_channel::{ImAgentPort, ImChannelService, ImChannelServiceConfig};

/// A provider send slow enough that the runtime keeps producing while the
/// channel is blocked on it — the condition a lagged subscription reports.
const SLOW_SEND: Duration = Duration::from_millis(400);

/// `configure_provider_secret_store` is process-global, so integration tests
/// that point it at different temp directories must not run concurrently.
static SECRET_STORE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct FakeTelegram {
    updates: Mutex<VecDeque<Value>>,
    sent: Mutex<Vec<Value>>,
    edited: Mutex<Vec<Value>>,
    callbacks: Mutex<Vec<Value>>,
    topics: Mutex<Vec<Value>>,
    topic_edits: Mutex<Vec<Value>>,
    reactions: Mutex<Vec<Value>>,
    /// How many `sendMessage` calls still take `SLOW_SEND`, so a test can make
    /// the runtime produce faster than the channel drains.
    slow_sends: AtomicU32,
    notify: Notify,
    next_message_id: AtomicI64,
}

impl FakeTelegram {
    fn new() -> Self {
        Self {
            updates: Mutex::new(VecDeque::new()),
            sent: Mutex::new(Vec::new()),
            edited: Mutex::new(Vec::new()),
            callbacks: Mutex::new(Vec::new()),
            topics: Mutex::new(Vec::new()),
            topic_edits: Mutex::new(Vec::new()),
            reactions: Mutex::new(Vec::new()),
            slow_sends: AtomicU32::new(0),
            notify: Notify::new(),
            next_message_id: AtomicI64::new(1),
        }
    }

    fn push(&self, update: Value) {
        self.updates.lock().expect("updates").push_back(update);
        self.notify.notify_waiters();
    }

    fn sent_texts(&self) -> Vec<String> {
        self.sent
            .lock()
            .expect("sent")
            .iter()
            .filter_map(|body| body.get("text").and_then(Value::as_str).map(str::to_string))
            .collect()
    }

    /// The `callback_data` of the newest button whose label is `label`.
    fn button_action(&self, label: &str) -> Option<String> {
        let sent = self.sent.lock().expect("sent");
        for body in sent.iter().rev() {
            let Some(rows) = body
                .pointer("/reply_markup/inline_keyboard")
                .and_then(Value::as_array)
            else {
                continue;
            };
            for row in rows {
                let Some(buttons) = row.as_array() else {
                    continue;
                };
                for button in buttons {
                    if button.get("text").and_then(Value::as_str) == Some(label) {
                        return button
                            .get("callback_data")
                            .and_then(Value::as_str)
                            .map(str::to_string);
                    }
                }
            }
        }
        None
    }

    /// The text and `callback_data` of the newest button whose text starts
    /// with `prefix`, and how many buttons that message carries.
    fn button_starting_with(&self, prefix: &str) -> Option<(String, String, usize)> {
        let sent = self.sent.lock().expect("sent");
        for body in sent.iter().rev() {
            let Some(rows) = body
                .pointer("/reply_markup/inline_keyboard")
                .and_then(Value::as_array)
            else {
                continue;
            };
            let buttons: Vec<&Value> = rows.iter().filter_map(Value::as_array).flatten().collect();
            for button in &buttons {
                let Some(text) = button.get("text").and_then(Value::as_str) else {
                    continue;
                };
                if text.starts_with(prefix) {
                    let data = button.get("callback_data").and_then(Value::as_str)?;
                    return Some((text.to_string(), data.to_string(), buttons.len()));
                }
            }
        }
        None
    }

    fn callback_data(&self) -> Option<String> {
        self.sent.lock().expect("sent").iter().find_map(|body| {
            body.pointer("/reply_markup/inline_keyboard/0/0/callback_data")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
    }
}

/// The bytes `getFile` points at.
async fn fake_file(
    Path((_token, _path)): Path<(String, String)>,
    State(_state): State<Arc<FakeTelegram>>,
) -> impl IntoResponse {
    vec![0xff, 0xd8, 0xff, 0xe0, 0x00]
}

async fn fake_telegram(
    State(state): State<Arc<FakeTelegram>>,
    Path((_token, method)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let result = match method.as_str() {
        "getMe" => json!({ "username": "fake_vibex_bot", "first_name": "Fake" }),
        "getChat" => json!({ "id": 42, "type": "private", "title": "Fake DM" }),
        "getFile" => json!({ "file_path": "documents/file_1.jpg", "file_size": 5 }),
        "getUpdates" => {
            if state.updates.lock().expect("updates").is_empty() {
                let _ =
                    tokio::time::timeout(Duration::from_millis(250), state.notify.notified()).await;
            }
            let updates: Vec<Value> = state.updates.lock().expect("updates").drain(..).collect();
            json!(updates)
        }
        "sendMessage" => {
            if state
                .slow_sends
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            {
                tokio::time::sleep(SLOW_SEND).await;
            }
            state.sent.lock().expect("sent").push(body);
            let id = state.next_message_id.fetch_add(1, Ordering::Relaxed);
            json!({ "message_id": id })
        }
        "editMessageText" => {
            state.edited.lock().expect("edited").push(body);
            Value::Bool(true)
        }
        "setMyCommands" | "sendChatAction" => Value::Bool(true),
        "setMessageReaction" => {
            state.reactions.lock().expect("reactions").push(body);
            Value::Bool(true)
        }
        "answerCallbackQuery" => {
            state.callbacks.lock().expect("callbacks").push(body);
            Value::Bool(true)
        }
        "createForumTopic" => {
            state.topics.lock().expect("topics").push(body);
            json!({ "message_thread_id": 777 })
        }
        "editForumTopic" => {
            state.topic_edits.lock().expect("topic_edits").push(body);
            Value::Bool(true)
        }
        other => {
            return Json(json!({
                "ok": false,
                "error_code": 404,
                "description": format!("unhandled method {other}"),
            }));
        }
    };
    Json(json!({ "ok": true, "result": result }))
}

struct MockAgent {
    timeline: broadcast::Sender<TimelineLiveEvent>,
    sessions: broadcast::Sender<AgentSession>,
    notifications: broadcast::Sender<AgentNotificationIntent>,
    session: AgentSession,
    selection: SessionRuntimeSelection,
    pending: Mutex<Option<PermissionRequest>>,
    pending_elicitation: Mutex<Option<vibex_core::ElicitationRequest>>,
    prompts: Mutex<Vec<String>>,
    /// The message-level effort of each accepted prompt. The real coordinator
    /// rejects a request whose effort disagrees with its selection, so the
    /// fake records the value the channel actually sent.
    prompt_efforts: Mutex<Vec<Option<String>>>,
    created_selections: Mutex<Vec<SessionRuntimeSelection>>,
    /// Every runtime selection the channel has applied.
    applied_selections: Mutex<Vec<SessionRuntimeSelection>>,
    /// The newest user timeline item the mock published, with its text.
    last_user_item: Mutex<Option<(String, String)>>,
    next_sequence: AtomicI64,
    attachments: Mutex<Vec<Vec<vibex_core::MessageAttachment>>>,
    resolutions: Mutex<Vec<PermissionResolution>>,
    elicitations: Mutex<Vec<vibex_core::ElicitationResolution>>,
}

impl MockAgent {
    fn new() -> Self {
        let (timeline, _) = broadcast::channel(32);
        let (sessions, _) = broadcast::channel(32);
        let (notifications, _) = broadcast::channel(32);
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "Fake session".to_string(),
            project_id: ProjectId::new(),
            workspace_id: WorkspaceId::new(),
            workspace_root: "/tmp/fake-im-workspace".to_string(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
            agent_id: AgentId::parse("claude").expect("agent id"),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: Default::default(),
            terminal: None,
        };
        let selection = SessionRuntimeSelection {
            reasoning_effort: Some("high".to_string()),
            ..SessionRuntimeSelection::provider(
                session.agent_id.clone(),
                ProviderProfileId::new(),
                "fake-model",
            )
        };
        Self {
            timeline,
            sessions,
            notifications,
            session,
            selection,
            pending: Mutex::new(None),
            pending_elicitation: Mutex::new(None),
            prompts: Mutex::new(Vec::new()),
            prompt_efforts: Mutex::new(Vec::new()),
            created_selections: Mutex::new(Vec::new()),
            applied_selections: Mutex::new(Vec::new()),
            last_user_item: Mutex::new(None),
            next_sequence: AtomicI64::new(100),
            attachments: Mutex::new(Vec::new()),
            resolutions: Mutex::new(Vec::new()),
            elicitations: Mutex::new(Vec::new()),
        }
    }

    /// A reaction notice naming the user item it decorates.
    fn reaction_item(&self, sequence: i64, item_id: &str, emoji: &str) -> TimelineItem {
        let mut item = self.item(
            sequence,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: emoji.to_string(),
            }),
        );
        item.provider_correlation_id =
            Some(format!("{VIBEX_USE_REACTION_CORRELATION_PREFIX}{item_id}"));
        item
    }

    fn item(&self, sequence: i64, payload: TimelinePayload) -> TimelineItem {
        TimelineItem {
            id: TimelineItemId::new(),
            session_id: self.session.id.clone(),
            sequence,
            timestamp_ms: unix_timestamp_ms(),
            source: TimelineSource::Agent,
            kind: payload.kind(),
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload,
        }
    }
}

#[async_trait]
impl ImAgentPort for MockAgent {
    fn subscribe_timeline(&self) -> broadcast::Receiver<TimelineLiveEvent> {
        self.timeline.subscribe()
    }

    fn subscribe_session_updates(&self) -> broadcast::Receiver<AgentSession> {
        self.sessions.subscribe()
    }

    fn subscribe_notifications(&self) -> broadcast::Receiver<AgentNotificationIntent> {
        self.notifications.subscribe()
    }

    async fn get_session(&self, _session_id: &VibexSessionId) -> VibexResult<AgentSession> {
        Ok(self.session.clone())
    }

    async fn list_sessions(&self, _include_archived: bool) -> VibexResult<Vec<AgentSession>> {
        Ok(vec![self.session.clone()])
    }

    async fn fetch_timeline(&self, _request: FetchTimelineRequest) -> VibexResult<TimelinePage> {
        let mut items = self
            .pending
            .lock()
            .expect("pending")
            .clone()
            .map(|request| vec![self.item(7, TimelinePayload::PermissionRequest(request))])
            .unwrap_or_default();
        if let Some(request) = self
            .pending_elicitation
            .lock()
            .expect("pending elicitation")
            .clone()
        {
            items.push(self.item(9, TimelinePayload::ElicitationRequest(request)));
        }
        Ok(TimelinePage {
            session_id: self.session.id.clone(),
            items,
            start_sequence: Some(7),
            end_sequence: Some(7),
            has_older: false,
            has_newer: false,
            starts_at_turn_start: true,
            leading_turn_start: None,
            omitted: None,
        })
    }

    async fn runtime_selection(
        &self,
        _session_id: &VibexSessionId,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        Ok(AgentSessionRuntimeSelectionState {
            desired: self.selection.clone(),
            effective: self.selection.clone(),
            status: SessionRuntimeSelectionStatus::Ready,
            session_revision: 1,
            selection_revision: 1,
            current_binding_id: None,
            activation_generation: 1,
            pending_switch_id: None,
            actionable_error: None,
        })
    }

    async fn create_session(
        &self,
        request: CreateAgentSessionRequest,
    ) -> VibexResult<AgentSession> {
        self.created_selections
            .lock()
            .expect("created selections")
            .push(request.runtime);
        Ok(self.session.clone())
    }

    async fn send_message(
        &self,
        request: SendAgentMessageRequest,
    ) -> VibexResult<Vec<TimelineItem>> {
        // Mirror the coordinator's contract check, so a channel that builds a
        // request the runtime would refuse fails here instead of in production.
        if request.reasoning_effort != request.desired_runtime.reasoning_effort {
            return Err(vibex_core::VibexError::validation(
                "message_submission_runtime_config_mismatch",
                "message reasoning effort must match the desired runtime selection",
            ));
        }
        self.prompt_efforts
            .lock()
            .expect("prompt efforts")
            .push(request.reasoning_effort);
        self.prompts
            .lock()
            .expect("prompts")
            .push(request.text.clone());
        // The real dispatcher appends the user item with the request's
        // correlation and publishes it; a reaction later names that item.
        let sequence = self.next_sequence.fetch_add(1, Ordering::SeqCst);
        let payload = TimelinePayload::UserMessage(UserMessagePayload {
            text: request.text.clone(),
            ..Default::default()
        });
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: self.session.id.clone(),
            sequence,
            timestamp_ms: unix_timestamp_ms(),
            source: TimelineSource::User,
            kind: payload.kind(),
            correlation_id: request.correlation_id.clone(),
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: TimelinePayloadDepth::Detail,
            payload,
        };
        *self.last_user_item.lock().expect("user item") =
            Some((item.id.as_str().to_string(), request.text.clone()));
        let _ = self.timeline.send(TimelineLiveEvent {
            session_id: self.session.id.clone(),
            sequence,
            item,
        });
        self.attachments
            .lock()
            .expect("attachments")
            .push(request.attachments);
        Ok(Vec::new())
    }

    async fn set_desired_runtime(
        &self,
        request: SetDesiredAgentSessionRuntimeRequest,
    ) -> VibexResult<AgentSessionRuntimeSelectionState> {
        self.applied_selections
            .lock()
            .expect("applied")
            .push(request.desired.clone());
        Ok(AgentSessionRuntimeSelectionState {
            desired: request.desired,
            effective: self.selection.clone(),
            status: SessionRuntimeSelectionStatus::Ready,
            session_revision: 2,
            selection_revision: 2,
            current_binding_id: None,
            activation_generation: 1,
            pending_switch_id: None,
            actionable_error: None,
        })
    }

    async fn runtime_options(&self, _session_id: &VibexSessionId) -> VibexResult<ImRuntimeOptions> {
        Ok(ImRuntimeOptions {
            session_revision: 1,
            selection_revision: 1,
            current: self.selection.clone(),
            agent_label: "Claude Code".to_string(),
            model_label: "Fake Model".to_string(),
            effort_label: Some("high".to_string()),
            mode_label: None,
            agents: vec![
                ImRuntimeAgentChoice {
                    agent_id: self.selection.agent_id.clone(),
                    auth_source: self.selection.auth_source.clone(),
                    model: self.selection.model.clone(),
                    agent_label: "Claude Code".to_string(),
                    current: true,
                },
                ImRuntimeAgentChoice {
                    agent_id: AgentId::parse("codex").expect("agent id"),
                    auth_source: self.selection.auth_source.clone(),
                    model: self.selection.model.clone(),
                    agent_label: "Codex".to_string(),
                    current: false,
                },
            ],
            providers: vec![
                ImRuntimeProviderChoice {
                    auth_source: self.selection.auth_source.clone(),
                    model: self.selection.model.clone(),
                    label: "Anthropic".to_string(),
                    current: true,
                },
                ImRuntimeProviderChoice {
                    auth_source: RuntimeAuthSource::provider_profile(
                        ProviderProfileId::parse("provider_test_proxy").expect("profile id"),
                    ),
                    model: RuntimeModelSelection::explicit("other-model"),
                    label: "Local Proxy".to_string(),
                    current: false,
                },
            ],
            models: vec![
                ImRuntimeChoice {
                    id: "fake-model".to_string(),
                    label: "Fake Model".to_string(),
                    current: true,
                },
                ImRuntimeChoice {
                    id: "other-model".to_string(),
                    label: "Other Model".to_string(),
                    current: false,
                },
            ],
            efforts: vec![
                ImRuntimeChoice {
                    id: String::new(),
                    label: "Default".to_string(),
                    current: false,
                },
                ImRuntimeChoice {
                    id: "high".to_string(),
                    label: "High".to_string(),
                    current: true,
                },
            ],
            modes: Vec::new(),
        })
    }

    async fn interrupt(&self, _session_id: &VibexSessionId) -> VibexResult<()> {
        Ok(())
    }

    async fn resolve_permission(
        &self,
        request: ResolvePermissionRequest,
    ) -> VibexResult<TimelineItem> {
        self.resolutions
            .lock()
            .expect("resolutions")
            .push(request.resolution.clone());
        Ok(self.item(8, TimelinePayload::PermissionResolution(request.resolution)))
    }

    async fn resolve_elicitation(
        &self,
        request: ResolveElicitationRequest,
    ) -> VibexResult<TimelineItem> {
        self.elicitations
            .lock()
            .expect("elicitations")
            .push(request.resolution.clone());
        Ok(self.item(
            9,
            TimelinePayload::ElicitationResolution(request.resolution),
        ))
    }
}

fn message_update(update_id: i64, text: &str) -> Value {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1,
            "text": text,
            "chat": { "id": 42, "type": "private" },
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" }
        }
    })
}

fn callback_update(update_id: i64, action_id: &str) -> Value {
    json!({
        "update_id": update_id,
        "callback_query": {
            "id": format!("callback-{update_id}"),
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" },
            "data": action_id,
            "message": {
                "message_id": update_id,
                "chat": { "id": 42, "type": "private" }
            }
        }
    })
}

async fn wait_for<F, Fut>(mut condition: F, label: &str)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..120 {
        if condition().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {label}");
}

fn seed_session(conn: &rusqlite::Connection, agent: &MockAgent) {
    let now = unix_timestamp_ms();
    conn.execute(
        "INSERT INTO projects (project_id, name, root_path, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        rusqlite::params![
            agent.session.project_id.as_str(),
            "Fake project",
            agent.session.workspace_root,
            now
        ],
    )
    .expect("project");
    conn.execute(
        "INSERT INTO workspaces (workspace_id, project_id, root_path, mode, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        rusqlite::params![
            agent.session.workspace_id.as_str(),
            agent.session.project_id.as_str(),
            agent.session.workspace_root,
            "current_checkout",
            now
        ],
    )
    .expect("workspace");
    conn.execute(
        "INSERT INTO agent_sessions (
            session_id, title, project_id, workspace_id, workspace_root, workspace_mode,
            state, permission_mode, ask_on_risk, bypass_all_permissions,
            created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        rusqlite::params![
            agent.session.id.as_str(),
            agent.session.title,
            agent.session.project_id.as_str(),
            agent.session.workspace_id.as_str(),
            agent.session.workspace_root,
            "current_checkout",
            "idle",
            "workspace_write",
            1,
            0,
            now
        ],
    )
    .expect("session");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn telegram_pairing_commands_and_approval_round_trip() {
    let _secret_store_guard = SECRET_STORE_LOCK.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().to_path_buf();
    let db_path = home.join("vibex.db");
    vibex_config_switch::secrets::configure_provider_secret_store(
        vibex_config_switch::secrets::ProviderSecretStoreConfig::host_file(&home),
    );
    let mut conn = vibex_db::open_database(&db_path).expect("db");
    vibex_db::apply_migrations(&mut conn).expect("migrate");

    let agent = Arc::new(MockAgent::new());
    seed_session(&conn, &agent);
    drop(conn);

    let fake = Arc::new(FakeTelegram::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("addr");
    let router = Router::new()
        .route("/file/bot{token}/{*path}", get(fake_file))
        .route("/bot{token}/{method}", post(fake_telegram))
        .with_state(Arc::clone(&fake));
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("fake server");
    });

    let agent_port: Arc<dyn ImAgentPort> = agent.clone();
    let service = Arc::new(
        ImChannelService::new(ImChannelServiceConfig {
            db_path: db_path.clone(),
            home_dir: home,
            agent: agent_port,
            telegram_api_base: Some(format!("http://{address}")),
            lark_api_base: None,
            locale: Some("en".to_string()),
        })
        .expect("service"),
    );
    service.start().await.expect("start");
    let channel = service
        .create_channel(ImChannelDraft {
            display_name: "Fake bot".to_string(),
            config: ImChannelConfig::Telegram(vibex_core::ImTelegramConfig {
                chat_id: "42".to_string(),
                topic_mode: false,
                require_mention_in_groups: false,
            }),
            default_session: None,
            event_filter: Vec::new(),
            locale: Some("en".to_string()),
        })
        .await
        .expect("create channel");
    service
        .set_bot_token(&channel.channel_id, "123:fake-token")
        .await
        .expect("token");
    service
        .set_channel_enabled(&channel.channel_id, true)
        .await
        .expect("enable");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let pairing = service
        .create_pairing_code(ImPairingRequest {
            channel_id: channel.channel_id.clone(),
            ttl_ms: Some(60_000),
            scope: vibex_core::ImPairingScope::Direct,
            target_chat_id: None,
        })
        .await
        .expect("pairing");
    fake.push(message_update(1, "/start"));
    fake.push(message_update(2, &format!("/pair {}", pairing.code)));
    wait_for(
        || async {
            service
                .list_principals(&channel.channel_id)
                .await
                .map(|principals| {
                    principals
                        .iter()
                        .any(|principal| principal.status == ImPrincipalStatus::Active)
                })
                .unwrap_or(false)
        },
        "pairing",
    )
    .await;

    // A code minted for a direct message is refused in a group, so a code
    // pasted into a group cannot pair everyone with it. The bot still sees the
    // message because the fake has no privacy mode.
    let group_code = service
        .create_pairing_code(ImPairingRequest {
            channel_id: channel.channel_id.clone(),
            ttl_ms: Some(60_000),
            scope: vibex_core::ImPairingScope::Direct,
            target_chat_id: None,
        })
        .await
        .expect("group code");
    fake.push(json!({
        "update_id": 41,
        "message": {
            "message_id": 41,
            "date": 1,
            "text": format!("/pair {}", group_code.code),
            "chat": { "id": -1001234, "type": "supergroup" },
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" }
        }
    }));
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("cannot be used in this chat"))
        },
        "group pairing rejection",
    )
    .await;

    fake.push(message_update(3, "/sessions"));
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("Sessions"))
        },
        "session list",
    )
    .await;

    fake.push(message_update(4, "/use 1"));
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("Bound to"))
        },
        "binding",
    )
    .await;

    fake.push(message_update(5, "hello fake"));
    wait_for(
        || async { !agent.prompts.lock().expect("prompts").is_empty() },
        "prompt",
    )
    .await;

    // A photo with a caption is one prompt carrying one file.
    fake.push(json!({
        "update_id": 51,
        "message": {
            "message_id": 51,
            "date": 1,
            "caption": "look at this",
            "photo": [
                { "file_id": "small", "file_size": 1, "width": 90, "height": 90 },
                { "file_id": "large", "file_size": 5, "width": 1280, "height": 1280 }
            ],
            "chat": { "id": 42, "type": "private" },
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" }
        }
    }));
    wait_for(
        || async { agent.attachments.lock().expect("attachments").len() >= 2 },
        "attachment prompt",
    )
    .await;
    let sent = agent
        .attachments
        .lock()
        .expect("attachments")
        .last()
        .cloned()
        .expect("attachment prompt");
    assert_eq!(sent.len(), 1, "one photo is one attachment");
    assert_eq!(sent[0].label, "photo-1.jpg");
    assert_eq!(sent[0].mime_type.as_deref(), Some("image/jpeg"));
    assert!(
        sent[0]
            .uri
            .as_deref()
            .is_some_and(|uri| uri.starts_with("data:image/jpeg;base64,")),
        "attachment bytes travel as a data URL"
    );
    assert_eq!(
        agent
            .prompts
            .lock()
            .expect("prompts")
            .last()
            .map(String::as_str),
        Some("look at this")
    );
    // Every prompt has to carry the bound session's reasoning level. The
    // session's selection sets one, which is the case that used to be rejected
    // as a config mismatch before the channel copied the value over.
    assert_eq!(
        agent.prompt_efforts.lock().expect("prompt efforts").last(),
        Some(&Some("high".to_string())),
        "a prompt carries the session's reasoning effort"
    );

    let request = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: agent.session.id.clone(),
        project_id: Some(agent.session.project_id.clone()),
        workspace_id: Some(agent.session.workspace_id.clone()),
        provider_request_id: Some("fake-request".to_string()),
        risk_category: vibex_core::PermissionRiskCategory::Command,
        title: "Run fake tests".to_string(),
        details: vec![PermissionActionDetail {
            label: "Command".to_string(),
            value: "cargo test".to_string(),
        }],
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: vec![
            PermissionResponseOption {
                option_id: "allow".to_string(),
                label: "Allow".to_string(),
                response: PermissionResponseKind::Approve,
            },
            PermissionResponseOption {
                option_id: "deny".to_string(),
                label: "Deny".to_string(),
                response: PermissionResponseKind::Deny,
            },
        ],
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: Some(unix_timestamp_ms() + 60_000),
    };
    *agent.pending.lock().expect("pending") = Some(request.clone());
    agent
        .timeline
        .send(TimelineLiveEvent {
            session_id: agent.session.id.clone(),
            sequence: 7,
            item: agent.item(7, TimelinePayload::PermissionRequest(request)),
        })
        .expect("timeline event");
    wait_for(|| async { fake.callback_data().is_some() }, "approval card").await;
    let action_id = fake.callback_data().expect("callback data");
    fake.push(json!({
        "update_id": 6,
        "callback_query": {
            "id": "callback-1",
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" },
            "data": action_id,
            "message": {
                "message_id": 1,
                "chat": { "id": 42, "type": "private" }
            }
        }
    }));
    wait_for(
        || async { !agent.resolutions.lock().expect("resolutions").is_empty() },
        "approval resolution",
    )
    .await;
    assert!(
        fake.callbacks
            .lock()
            .expect("callbacks")
            .iter()
            .any(|body| body.get("callback_query_id").and_then(Value::as_str) == Some("callback-1")),
        "callback was acknowledged"
    );
    wait_for(
        || async {
            fake.edited.lock().expect("edited").iter().any(|body| {
                body.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.contains("Approved"))
            })
        },
        "approval card edit",
    )
    .await;

    // The card and the desktop can answer at the same moment. Replaying the
    // same button must not resolve twice, and the second press must be told the
    // action is gone rather than silently ignored.
    fake.push(json!({
        "update_id": 7,
        "callback_query": {
            "id": "callback-2",
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" },
            "data": action_id,
            "message": {
                "message_id": 1,
                "chat": { "id": 42, "type": "private" }
            }
        }
    }));
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("already handled"))
        },
        "duplicate press rejection",
    )
    .await;
    assert_eq!(
        agent.resolutions.lock().expect("resolutions").len(),
        1,
        "a replayed button resolves nothing"
    );

    let bindings: Vec<ImBindingSummary> = service
        .list_bindings(&channel.channel_id)
        .await
        .expect("bindings");
    assert_eq!(bindings.len(), 1);
    assert_eq!(agent.prompts.lock().expect("prompts").len(), 2);
    assert_eq!(agent.resolutions.lock().expect("resolutions").len(), 1);

    // Claude's plan approval offers two always-allow options. The chat gets
    // one button per option under its own label, a kind-only `/always` is
    // refused rather than guessed, and the button pressed is the option sent.
    let option = |id: &str, label: &str, response| PermissionResponseOption {
        option_id: id.to_string(),
        label: label.to_string(),
        response,
    };
    let plan = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: agent.session.id.clone(),
        project_id: Some(agent.session.project_id.clone()),
        workspace_id: Some(agent.session.workspace_id.clone()),
        provider_request_id: Some("plan-request".to_string()),
        risk_category: vibex_core::PermissionRiskCategory::Command,
        title: "Ready to code?".to_string(),
        details: Vec::new(),
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::AlwaysAllowForSession,
            PermissionResponseKind::Deny,
        ],
        response_options: vec![
            option(
                "exit-plan-bypass",
                "Yes, and bypass permissions",
                PermissionResponseKind::AlwaysAllowForSession,
            ),
            option(
                "exit-plan-auto",
                "Yes, and use auto mode",
                PermissionResponseKind::AlwaysAllowForSession,
            ),
            option(
                "exit-plan-default",
                "Yes, manually approve edits",
                PermissionResponseKind::Approve,
            ),
            option("reject", "No, keep planning", PermissionResponseKind::Deny),
        ],
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: Some(unix_timestamp_ms() + 60_000),
    };
    *agent.pending.lock().expect("pending") = Some(plan.clone());
    agent
        .timeline
        .send(TimelineLiveEvent {
            session_id: agent.session.id.clone(),
            sequence: 10,
            item: agent.item(10, TimelinePayload::PermissionRequest(plan)),
        })
        .expect("timeline event");
    wait_for(
        || async {
            fake.button_starting_with("Yes, and use auto mode")
                .is_some()
        },
        "plan approval card",
    )
    .await;
    let (_, auto_action, button_count) = fake
        .button_starting_with("Yes, and use auto mode")
        .expect("auto button");
    assert_eq!(button_count, 4, "one button per option");
    let (bypass_text, _, _) = fake
        .button_starting_with("Yes, and bypass permissions")
        .expect("bypass button");
    assert!(fake.button_starting_with("No, keep planning").is_some());
    assert!(
        fake.button_starting_with("Yes, manually approve edits")
            .is_some()
    );

    fake.push(message_update(53, "/always"));
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("more than one option of that kind"))
        },
        "ambiguous /always refusal",
    )
    .await;
    // A code names one option; `/deny` with an allow option's code is refused.
    let bypass_code = bypass_text
        .rsplit_once('(')
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .expect("short code")
        .to_string();
    fake.push(message_update(54, &format!("/deny {bypass_code}")));
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("an option of the other kind"))
        },
        "mismatched code refusal",
    )
    .await;
    assert_eq!(
        agent.resolutions.lock().expect("resolutions").len(),
        1,
        "neither refused command answered the card"
    );

    fake.push(callback_update(55, &auto_action));
    wait_for(
        || async { agent.resolutions.lock().expect("resolutions").len() >= 2 },
        "plan approval resolution",
    )
    .await;
    let resolution = agent
        .resolutions
        .lock()
        .expect("resolutions")
        .last()
        .cloned()
        .expect("resolution");
    assert_eq!(
        resolution.response,
        PermissionResponseKind::AlwaysAllowForSession
    );
    assert_eq!(
        resolution.provider_resolution_id.as_deref(),
        Some("exit-plan-auto"),
        "the auto button answers auto, never bypass"
    );

    // `/new` takes the same prompt path as a bound session, so it has to
    // survive the same reasoning-effort check.
    fake.push(message_update(52, "/new start a fresh session"));
    wait_for(
        || async { agent.prompts.lock().expect("prompts").len() >= 3 },
        "new session prompt",
    )
    .await;
    assert_eq!(
        agent
            .prompts
            .lock()
            .expect("prompts")
            .last()
            .map(String::as_str),
        Some("start a fresh session")
    );
    assert_eq!(
        agent
            .created_selections
            .lock()
            .expect("created selections")
            .last()
            .cloned(),
        Some(agent.selection.clone()),
        "/new reuses the selection it will then prompt with"
    );

    // A one-field question is answered with a button, not with a trip to Vibex.
    let elicitation = vibex_core::ElicitationRequest {
        id: vibex_core::RequestId::new(),
        session_id: agent.session.id.clone(),
        provider_request_id: Some("elicitation-1".to_string()),
        tool_call_id: None,
        message: "Continue with the plan?".to_string(),
        title: Some("Confirm".to_string()),
        description: None,
        fields: vec![vibex_core::ElicitationField {
            id: "confirm".to_string(),
            title: "Confirm".to_string(),
            description: None,
            required: true,
            kind: vibex_core::ElicitationFieldKind::Boolean { default: None },
        }],
        status: vibex_core::ElicitationRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
    };
    *agent.pending_elicitation.lock().expect("elicitation") = Some(elicitation.clone());
    agent
        .timeline
        .send(TimelineLiveEvent {
            session_id: agent.session.id.clone(),
            sequence: 9,
            item: agent.item(9, TimelinePayload::ElicitationRequest(elicitation.clone())),
        })
        .expect("timeline");
    wait_for(
        || async {
            fake.sent.lock().expect("sent").iter().any(|body| {
                body.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.contains("Continue with the plan?"))
            })
        },
        "elicitation card",
    )
    .await;
    let question = fake
        .sent
        .lock()
        .expect("sent")
        .iter()
        .find(|body| {
            body.get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains("Continue with the plan?"))
        })
        .cloned()
        .expect("question");
    assert_eq!(
        question
            .pointer("/reply_markup/inline_keyboard/0/0/text")
            .and_then(Value::as_str),
        Some("Yes")
    );
    let yes_action = question
        .pointer("/reply_markup/inline_keyboard/0/0/callback_data")
        .and_then(Value::as_str)
        .expect("yes action")
        .to_string();
    fake.push(json!({
        "update_id": 9,
        "callback_query": {
            "id": "callback-3",
            "from": { "id": 42, "is_bot": false, "first_name": "Tester" },
            "data": yes_action,
            "message": {
                "message_id": 1,
                "chat": { "id": 42, "type": "private" }
            }
        }
    }));
    wait_for(
        || async { !agent.elicitations.lock().expect("elicitations").is_empty() },
        "elicitation resolution",
    )
    .await;
    let answered = agent
        .elicitations
        .lock()
        .expect("elicitations")
        .first()
        .cloned()
        .expect("resolution");
    assert_eq!(
        answered.action,
        vibex_core::ElicitationResolutionAction::Accept
    );
    assert_eq!(
        answered.answers.get("confirm"),
        Some(&vibex_core::ElicitationAnswerValue::Boolean(true))
    );
    // The question was one field, so it never had to send the fallback notice.
    assert!(
        !fake
            .sent_texts()
            .iter()
            .any(|text| text.contains("open Vibex"))
    );

    // Every send leaves a row, and the row reaches a terminal state. The ack
    // for the last answer is still in flight when the resolution lands, so the
    // drain is waited for rather than asserted immediately.
    let conn = rusqlite::Connection::open(&db_path).expect("db");
    let queued_rows = || -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM im_messages
             WHERE direction = 'outbound' AND status = 'queued'",
            [],
            |row| row.get(0),
        )
        .expect("queued rows")
    };
    for _ in 0..100 {
        if queued_rows() == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(
        queued_rows(),
        0,
        "nothing is left queued after the sends return"
    );
    let outbound: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM im_messages WHERE direction = 'outbound'",
            [],
            |row| row.get(0),
        )
        .expect("outbound rows");
    assert!(outbound > 0, "a delivered message is recorded");
    let with_external_id: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM im_messages
             WHERE direction = 'outbound' AND external_message_id IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("external ids");
    assert!(with_external_id > 0, "the provider id is kept");
    // The log stores a preview and a digest, never the whole answer.
    let preview_too_long: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM im_messages
             WHERE direction = 'outbound' AND LENGTH(content_preview) > 256",
            [],
            |row| row.get(0),
        )
        .expect("preview bounds");
    assert_eq!(preview_too_long, 0);
    drop(conn);

    // `/status` offers pickers. A picker button carries no value at all, so
    // pressing it has to open the card instead of failing to parse a payload.
    fake.push(message_update(60, "/status"));
    // The picker buttons are the status card's own shape; waiting on the
    // session title would match the `/sessions` list sent earlier.
    wait_for(
        || async { fake.button_action("Model").is_some() },
        "status card",
    )
    .await;
    let model_menu = fake
        .button_action("Model")
        .expect("the status card offers the model picker");
    fake.push(callback_update(61, &model_menu));
    wait_for(
        || async { fake.button_action("Other Model").is_some() },
        "model card",
    )
    .await;
    assert!(
        !fake
            .sent_texts()
            .iter()
            .any(|text| text.contains("could not be encoded")),
        "a picker button must not be parsed as a value"
    );

    let other_model = fake
        .button_action("Other Model")
        .expect("the model card offers the other model");
    fake.push(callback_update(62, &other_model));
    wait_for(
        || async {
            agent
                .applied_selections
                .lock()
                .expect("applied")
                .last()
                .and_then(|selection| selection.model.model_id().map(str::to_string))
                .as_deref()
                == Some("other-model")
        },
        "model applied",
    )
    .await;

    // `/provider` is its own switch: it changes where the Agent runs without
    // changing which Agent it is, and it is the command that owns the source.
    fake.push(message_update(63, "/provider"));
    wait_for(
        || async { fake.button_action("Local Proxy").is_some() },
        "provider card",
    )
    .await;
    let proxy = fake
        .button_action("Local Proxy")
        .expect("the provider card offers the other source");
    fake.push(callback_update(64, &proxy));
    wait_for(
        || async { agent.applied_selections.lock().expect("applied").len() >= 2 },
        "provider applied",
    )
    .await;
    assert!(
        !fake
            .sent_texts()
            .iter()
            .any(|text| text.contains("Could not apply that")),
        "the provider switch is accepted"
    );

    // An Agent reaction reaches the chat message it reacted to: the prompt
    // carries a correlation, the dispatcher publishes the user item with it,
    // and the reaction notice names that item.
    fake.push(message_update(70, "react to me"));
    wait_for(
        || async {
            agent
                .last_user_item
                .lock()
                .expect("user item")
                .as_ref()
                .is_some_and(|(_, text)| text == "react to me")
        },
        "user item for the reaction",
    )
    .await;
    let user_item = agent
        .last_user_item
        .lock()
        .expect("user item")
        .clone()
        .expect("user item");
    let _ = agent.timeline.send(TimelineLiveEvent {
        session_id: agent.session.id.clone(),
        sequence: 300,
        item: agent.reaction_item(300, &user_item.0, "👍"),
    });
    wait_for(
        || async { !fake.reactions.lock().expect("reactions").is_empty() },
        "mirrored reaction",
    )
    .await;
    let reaction = {
        let reactions = fake.reactions.lock().expect("reactions");
        reactions.last().cloned().expect("reaction")
    };
    assert_eq!(
        reaction.get("message_id").and_then(Value::as_i64),
        Some(70),
        "the reaction lands on the message the reader sent"
    );
    assert_eq!(
        reaction
            .pointer("/reaction/0/emoji")
            .and_then(Value::as_str),
        Some("👍")
    );

    // The status card is authored Markdown, so Telegram gets HTML: a card that
    // leaked its `**` would mean the rendering path was bypassed.
    assert!(
        fake.sent_texts()
            .iter()
            .any(|text| text.contains("<b>") && text.contains("<pre>")),
        "the status card arrives rendered"
    );
    assert!(
        !fake.sent_texts().iter().any(|text| text.contains("**")),
        "no card leaks raw Markdown"
    );

    // A streamed turn: the live message the turn already owns is edited as
    // deltas arrive, and the final answer lands in that same message rendered
    // as HTML instead of being sent again.
    wait_for(
        || async { fake.sent_texts().iter().any(|text| text.contains("⏳")) },
        "live progress message",
    )
    .await;
    let session = agent.session.clone();
    let _ = agent.sessions.send(AgentSession {
        state: AgentSessionState::Running,
        ..session.clone()
    });
    let _ = agent.timeline.send(TimelineLiveEvent {
        session_id: session.id.clone(),
        sequence: 21,
        item: agent.item(
            21,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "**streamed**".to_string(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::FinalAnswer),
            }),
        ),
    });
    let _ = agent.timeline.send(TimelineLiveEvent {
        session_id: session.id.clone(),
        sequence: 22,
        item: agent.item(
            22,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "**streamed** answer".to_string(),
                is_final: true,
            }),
        ),
    });
    wait_for(
        || async {
            fake.edited.lock().expect("edited").iter().any(|body| {
                body.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.contains("<b>streamed</b> answer"))
            })
        },
        "streamed final answer",
    )
    .await;
    let final_edit_parse_mode = {
        let edits = fake.edited.lock().expect("edited");
        edits
            .iter()
            .find(|body| {
                body.get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.contains("<b>streamed</b> answer"))
            })
            .and_then(|body| body.get("parse_mode"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    assert_eq!(
        final_edit_parse_mode.as_deref(),
        Some("HTML"),
        "the final edit is rendered, not raw Markdown"
    );
    assert!(
        fake.sent_texts()
            .iter()
            .any(|text| text.contains("streamed")),
        "a text block is streamed into a message of its own"
    );
    assert!(
        !fake.sent_texts().iter().any(|text| text.contains("answer")),
        "the final answer finishes that message instead of being sent again"
    );

    service.stop().await;
    server.abort();
}

/// A burst of live events that the channel cannot keep up with.
///
/// One slow send blocks the event loop, and more events than the broadcast ring
/// holds arrive behind it, so the subscription reports the backlog the way the
/// real runtime does when it produces faster than a chat can be written to.
async fn lag_the_subscription(fake: &Arc<FakeTelegram>, agent: &Arc<MockAgent>, sequence: i64) {
    fake.slow_sends.store(1, Ordering::SeqCst);
    let _ = agent.timeline.send(TimelineLiveEvent {
        session_id: agent.session.id.clone(),
        sequence,
        item: agent.item(
            sequence,
            TimelinePayload::Error(TimelineErrorPayload {
                code: "fake_slow_send".to_string(),
                message: "the send that holds the loop".to_string(),
                recoverable: true,
            }),
        ),
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Well past the ring's capacity, so the receiver must report a lag.
    for offset in 0..64 {
        let _ = agent.timeline.send(TimelineLiveEvent {
            session_id: agent.session.id.clone(),
            sequence: sequence + 1 + offset,
            item: agent.item(
                sequence + 1 + offset,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: format!("queued {offset}"),
                    ..Default::default()
                }),
            ),
        });
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lagged_subscription_tells_the_chat_once_and_keeps_its_card() {
    let _secret_store_guard = SECRET_STORE_LOCK.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().to_path_buf();
    let db_path = home.join("vibex.db");
    vibex_config_switch::secrets::configure_provider_secret_store(
        vibex_config_switch::secrets::ProviderSecretStoreConfig::host_file(&home),
    );
    let mut conn = vibex_db::open_database(&db_path).expect("db");
    vibex_db::apply_migrations(&mut conn).expect("migrate");

    let agent = Arc::new(MockAgent::new());
    seed_session(&conn, &agent);
    drop(conn);

    let fake = Arc::new(FakeTelegram::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("addr");
    let router = Router::new()
        .route("/file/bot{token}/{*path}", get(fake_file))
        .route("/bot{token}/{method}", post(fake_telegram))
        .with_state(Arc::clone(&fake));
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("fake server");
    });

    let agent_port: Arc<dyn ImAgentPort> = agent.clone();
    let service = Arc::new(
        ImChannelService::new(ImChannelServiceConfig {
            db_path: db_path.clone(),
            home_dir: home,
            agent: agent_port,
            telegram_api_base: Some(format!("http://{address}")),
            lark_api_base: None,
            locale: Some("en".to_string()),
        })
        .expect("service"),
    );
    service.start().await.expect("start");
    let channel = service
        .create_channel(ImChannelDraft {
            display_name: "Lag bot".to_string(),
            config: ImChannelConfig::Telegram(vibex_core::ImTelegramConfig {
                chat_id: "42".to_string(),
                topic_mode: false,
                require_mention_in_groups: false,
            }),
            default_session: None,
            event_filter: Vec::new(),
            locale: Some("en".to_string()),
        })
        .await
        .expect("create channel");
    service
        .set_bot_token(&channel.channel_id, "123:fake-token")
        .await
        .expect("token");
    service
        .set_channel_enabled(&channel.channel_id, true)
        .await
        .expect("enable");
    tokio::time::sleep(Duration::from_millis(300)).await;

    let pairing = service
        .create_pairing_code(ImPairingRequest {
            channel_id: channel.channel_id.clone(),
            ttl_ms: Some(60_000),
            scope: vibex_core::ImPairingScope::Direct,
            target_chat_id: None,
        })
        .await
        .expect("pairing");
    fake.push(message_update(1, "/start"));
    fake.push(message_update(2, &format!("/pair {}", pairing.code)));
    wait_for(
        || async {
            service
                .list_principals(&channel.channel_id)
                .await
                .map(|principals| {
                    principals
                        .iter()
                        .any(|principal| principal.status == ImPrincipalStatus::Active)
                })
                .unwrap_or(false)
        },
        "pairing",
    )
    .await;

    // Pairing creates the principal; the binding is what routes a session's
    // live events to that chat. A real channel binds through `/sessions`; the
    // row is written directly so the test can start from a bound chat.
    let binding_id = vibex_core::ImBindingId::new();
    let now = unix_timestamp_ms();
    let conn = rusqlite::Connection::open(&db_path).expect("db");
    conn.execute(
        "INSERT INTO im_bindings (
            binding_id, channel_id, external_chat_id, thread_key, thread_kind, session_id,
            created_by_principal_id, status, last_delivered_sequence, title,
            title_sync_enabled, provider_payload_json, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, '42', '', NULL, ?3, NULL, 'active', 0, ?4, 0, NULL, ?5, ?5)",
        rusqlite::params![
            binding_id.as_str(),
            channel.channel_id.as_str(),
            agent.session.id.as_str(),
            agent.session.title,
            now
        ],
    )
    .expect("binding");
    drop(conn);

    // An approval the chat already holds buttons for. A backlog must not send
    // it a second time: the message on screen is the one that resolves it.
    let request = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: agent.session.id.clone(),
        project_id: Some(agent.session.project_id.clone()),
        workspace_id: Some(agent.session.workspace_id.clone()),
        provider_request_id: Some("lag-request".to_string()),
        risk_category: vibex_core::PermissionRiskCategory::Command,
        title: "Run the lag tests".to_string(),
        details: vec![PermissionActionDetail {
            label: "Command".to_string(),
            value: "cargo test".to_string(),
        }],
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: vec![PermissionResponseOption {
            option_id: "allow".to_string(),
            label: "Allow".to_string(),
            response: PermissionResponseKind::Approve,
        }],
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    *agent.pending.lock().expect("pending") = Some(request.clone());
    let _ = agent.timeline.send(TimelineLiveEvent {
        session_id: agent.session.id.clone(),
        sequence: 7,
        item: agent.item(7, TimelinePayload::PermissionRequest(request)),
    });
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("Run the lag tests"))
        },
        "approval card",
    )
    .await;

    // Two backlogs in a row, the way a busy runtime reports them: the first
    // tells the chat, the second must stay quiet instead of repeating the same
    // line while the reader is already behind.
    lag_the_subscription(&fake, &agent, 100).await;
    wait_for(
        || async {
            fake.sent_texts()
                .iter()
                .any(|text| text.contains("fell behind"))
        },
        "lag notice",
    )
    .await;
    lag_the_subscription(&fake, &agent, 400).await;
    // Give the second recovery every chance to speak before proving it did not.
    tokio::time::sleep(Duration::from_millis(1_500)).await;

    let notices = fake
        .sent_texts()
        .into_iter()
        .filter(|text| text.contains("fell behind"))
        .count();
    assert_eq!(notices, 1, "one backlog is one notice, not one per reading");
    let cards = fake
        .sent_texts()
        .iter()
        .filter(|text| text.contains("Run the lag tests"))
        .count();
    assert_eq!(cards, 1, "a card already on screen is not sent again");

    service.stop().await;
    server.abort();
}
