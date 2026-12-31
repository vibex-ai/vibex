//! Deterministic mock-server & domain tests for CloudAssistantService and ManusConnector.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tempfile::TempDir;
use vibex_agent::AgentManager;
use vibex_core::{
    AgentId, AgentSession, AgentSessionSafety, AgentSessionState, BotAutonomyPreset, BotAvatar,
    BotBackingKind, BotEvent, BotExecutionPolicy, BotId, BotLookAroundConfig, BotMemoryConfig,
    BotPeerLinkPreset, BotRecord, BotReplyStyle, CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
    CloudAssistantAuthKind, CloudAssistantCapabilities, CloudAssistantConnectRequest,
    CloudAssistantConnectionState, CloudAssistantConnectorId, CloudAssistantConnectorSummary,
    CloudAssistantHandoffConsentDecision, CloudAssistantHandoffConversationMode,
    CloudAssistantHandoffGrantRequest, CloudAssistantHandoffOrigin, CloudAssistantHandoffPhase,
    CloudAssistantMessageOrigin, CloudAssistantNeedsYouKind, CloudAssistantOpenConversationRequest,
    CloudAssistantPollProfile, CloudAssistantResolveApprovalRequest,
    CloudAssistantResolveHandoffConsentRequest, TimelineItemId, TimelinePayload, VibexSessionId,
    WorkspaceMode, decode_cloud_message_origin, unix_timestamp_ms,
};
use vibex_db::{
    BotRepository, CloudAssistantRepository, SessionRepository, TimelineRepository,
    WorkspaceRepository, apply_migrations, open_database,
};

use super::manus::ManusConnector;
use super::{
    CloudAssistantCallbacks, CloudAssistantConnector, CloudAssistantHandle, CloudConnectorContext,
    CloudConnectorError, CloudConversationRead, CloudNormalizedMessage, CloudNormalizedMessageKind,
    CloudOutboundMessage, CloudRemoteAccountInfo, CloudRemoteConversation, CloudSendReceipt,
};

#[derive(Default)]
struct MockManusState {
    expected_key: String,
    user_id: String,
    messages: Vec<Value>,
    subtasks: Vec<Value>,
    send_calls: AtomicUsize,
    fail_next_send_with_502: AtomicUsize,
    confirm_calls: Vec<Value>,
    stop_calls: AtomicUsize,
}

async fn spawn_mock_manus(state: Arc<Mutex<MockManusState>>) -> String {
    async fn user_me(
        State(state): State<Arc<Mutex<MockManusState>>>,
        headers: axum::http::HeaderMap,
    ) -> (StatusCode, Json<Value>) {
        let guard = state.lock().unwrap();
        let key = headers
            .get("x-manus-api-key")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if key != guard.expected_key {
            return (
                StatusCode::UNAUTHORIZED,
                Json(
                    json!({ "ok": false, "error": { "code": "unauthenticated", "message": "Invalid key" } }),
                ),
            );
        }
        (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "user_id": guard.user_id,
                "name": "Manus User",
                "email": "user@manus.test"
            })),
        )
    }

    async fn agent_list() -> Json<Value> {
        Json(json!({
            "ok": true,
            "data": [
                { "id": "agent-default", "task_id": "agent-default-main_task", "nickname": "Main" },
                { "id": "agent-research", "task_id": "task_research_1", "nickname": "Research Desk" }
            ]
        }))
    }

    async fn task_detail(Query(params): Query<HashMap<String, String>>) -> Json<Value> {
        let id = params
            .get("task_id")
            .cloned()
            .unwrap_or_else(|| "agent-default-main_task".to_string());
        Json(json!({
            "ok": true,
            "task": { "id": id, "updated_at": 1_760_000_000_000i64 }
        }))
    }

    async fn task_list(State(state): State<Arc<Mutex<MockManusState>>>) -> Json<Value> {
        let guard = state.lock().unwrap();
        Json(json!({ "ok": true, "data": guard.subtasks.clone() }))
    }

    async fn task_list_messages(State(state): State<Arc<Mutex<MockManusState>>>) -> Json<Value> {
        let guard = state.lock().unwrap();
        Json(json!({ "ok": true, "messages": guard.messages.clone() }))
    }

    async fn task_send_message(
        State(state): State<Arc<Mutex<MockManusState>>>,
        Json(body): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        let mut guard = state.lock().unwrap();
        guard.send_calls.fetch_add(1, Ordering::SeqCst);
        if guard.fail_next_send_with_502.load(Ordering::SeqCst) > 0 {
            guard.fail_next_send_with_502.fetch_sub(1, Ordering::SeqCst);
            return (
                StatusCode::BAD_GATEWAY,
                Json(
                    json!({ "ok": false, "error": { "code": "unavailable", "message": "gateway timeout" } }),
                ),
            );
        }
        let text = body
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let seq = guard.messages.len() + 1;
        guard.messages.push(json!({
            "id": format!("ev_user_{seq}"),
            "type": "user_message",
            "timestamp": 1_760_000_000_000i64 + (seq as i64 * 1000),
            "user_message": { "content": text }
        }));
        (StatusCode::OK, Json(json!({ "ok": true })))
    }

    async fn task_stop(State(state): State<Arc<Mutex<MockManusState>>>) -> Json<Value> {
        let guard = state.lock().unwrap();
        guard.stop_calls.fetch_add(1, Ordering::SeqCst);
        Json(json!({ "ok": true }))
    }

    async fn task_confirm_action(
        State(state): State<Arc<Mutex<MockManusState>>>,
        Json(body): Json<Value>,
    ) -> Json<Value> {
        let mut guard = state.lock().unwrap();
        guard.confirm_calls.push(body);
        Json(json!({ "ok": true }))
    }

    let app = Router::new()
        .route("/v2/user.me", get(user_me))
        .route("/v2/agent.list", get(agent_list))
        .route("/v2/task.detail", get(task_detail))
        .route("/v2/task.list", get(task_list))
        .route("/v2/task.listMessages", get(task_list_messages))
        .route("/v2/task.sendMessage", post(task_send_message))
        .route("/v2/task.stop", post(task_stop))
        .route("/v2/task.confirmAction", post(task_confirm_action))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

type TestEventLog = Arc<Mutex<Vec<BotEvent>>>;
type TestWakeLog = Arc<Mutex<Vec<(BotId, VibexSessionId, String)>>>;
type TestRoomDeliveryLog = Arc<
    Mutex<
        Vec<(
            String,
            vibex_core::CloudAssistantHandoffRecord,
            Option<String>,
        )>,
    >,
>;

fn setup_test_service(
    mock_url: Option<&str>,
) -> (
    TempDir,
    std::path::PathBuf,
    CloudAssistantHandle,
    TestEventLog,
    TestWakeLog,
) {
    let (dir, db_path, handle, events, wakes, _room_deliveries) =
        setup_test_service_with_rooms(mock_url);
    (dir, db_path, handle, events, wakes)
}

fn setup_test_service_with_rooms(
    mock_url: Option<&str>,
) -> (
    TempDir,
    std::path::PathBuf,
    CloudAssistantHandle,
    TestEventLog,
    TestWakeLog,
    TestRoomDeliveryLog,
) {
    let dir = TempDir::new().unwrap();
    let home_dir = dir.path().join("home");
    std::fs::create_dir_all(&home_dir).unwrap();
    let db_path = dir.path().join("cloud-test.sqlite");
    {
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
    }
    let manager = Arc::new(AgentManager::new(&db_path).unwrap());
    let handle = CloudAssistantHandle::new(home_dir, db_path.clone(), manager);
    if let Some(url) = mock_url {
        handle.register_connector(Arc::new(ManusConnector::for_test_server(url, false)));
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let wakes = Arc::new(Mutex::new(Vec::new()));
    let room_deliveries = Arc::new(Mutex::new(Vec::new()));
    let events_ref = Arc::clone(&events);
    let wakes_ref = Arc::clone(&wakes);
    let rooms_ref = Arc::clone(&room_deliveries);
    handle.attach_callbacks(CloudAssistantCallbacks {
        emit_bot_event: Arc::new(move |ev| {
            events_ref.lock().unwrap().push(ev);
        }),
        wake_bot_info_only: Arc::new(move |bot_id, sid, prompt| {
            wakes_ref.lock().unwrap().push((bot_id, sid, prompt));
        }),
        deliver_room_handoff: Arc::new(move |room_id, handoff, full_reply| {
            rooms_ref
                .lock()
                .unwrap()
                .push((room_id, handoff, full_reply));
        }),
    });
    (dir, db_path, handle, events, wakes, room_deliveries)
}

fn seed_local_bot(db_path: &std::path::Path) -> (BotRecord, VibexSessionId) {
    let conn = open_database(db_path).unwrap();
    let now = unix_timestamp_ms();
    let session_id = VibexSessionId::new();
    let bot_id = BotId::new();
    let root = db_path
        .parent()
        .unwrap()
        .join(format!("local-bot-{}", bot_id.as_str()));
    std::fs::create_dir_all(&root).unwrap();
    let (project, workspace) =
        WorkspaceRepository::ensure(&conn, &root, WorkspaceMode::CurrentCheckout).unwrap();
    SessionRepository::insert(
        &conn,
        &AgentSession {
            id: session_id.clone(),
            title: "Local Home".to_string(),
            project_id: project.id,
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("claude").unwrap(),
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
        },
    )
    .unwrap();
    let bot = BotRecord {
        id: bot_id.clone(),
        slug: format!("local-{}", bot_id.as_str()),
        name: "DevBot".to_string(),
        description: "Local coding bot".to_string(),
        backing_kind: BotBackingKind::LocalRuntime,
        cloud_assistant_account_id: None,
        template_id: None,
        avatar: BotAvatar::default(),
        reply_style: BotReplyStyle::Concise,
        soul: String::new(),
        soul_sha256: String::new(),
        paused: false,
        first_look_completed: true,
        default_runtime: None,
        autonomy_preset: BotAutonomyPreset::Cautious,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        tools: Default::default(),
        execution_policy: BotExecutionPolicy::default(),
        allowed_project_ids: Vec::new(),
        skill_project_ids: Vec::new(),
        home_workspace_id: workspace.id,
        home_session_id: Some(session_id.clone()),
        accepted_offers: Vec::new(),
        memory_config: BotMemoryConfig::default(),
        look_around: BotLookAroundConfig::default(),
        peer_link_preset: BotPeerLinkPreset::Off,
        created_at_ms: now,
        updated_at_ms: now,
        archived_at_ms: None,
    };
    BotRepository::insert(&conn, &bot).unwrap();
    (bot, session_id)
}

#[tokio::test]
async fn manus_connect_duplicate_echo_dedup_external_app_and_unknown_outcome_never_retries() {
    let mock_state = Arc::new(Mutex::new(MockManusState {
        expected_key: "sk-manus-test-key".to_string(),
        user_id: "usr_42".to_string(),
        ..Default::default()
    }));
    let url = spawn_mock_manus(Arc::clone(&mock_state)).await;
    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(Some(&url));

    // 1. Connect creates Bot + Account + Primary session.
    let res = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("sk-manus-test-key".to_string()),
            display_name: Some("My Manus".to_string()),
            accent_color: Some("teal".to_string()),
            custom_silhouette: None,
        })
        .await
        .unwrap();
    assert!(!res.duplicate_reconnected);
    assert_eq!(res.bot.backing_kind, BotBackingKind::CloudAssistant);
    assert_eq!(
        res.account.connection_state,
        CloudAssistantConnectionState::Ready
    );

    // 2. Re-connecting the same remote account refreshes without duplicating Bot.
    let dup = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("sk-manus-test-key".to_string()),
            display_name: None,
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    assert!(dup.duplicate_reconnected);
    assert_eq!(dup.bot.id, res.bot.id);
    assert_eq!(handle.list_accounts().unwrap().len(), 1);

    // 3. Direct send + sync matches pending echo with zero duplicate user bubbles.
    let session_id = res.bot.home_session_id.clone().unwrap();
    handle
        .send_direct_message(
            &res.bot.id,
            Some(session_id.clone()),
            "Summarize Q4 launches".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();
    {
        let mut st = mock_state.lock().unwrap();
        st.messages.push(json!({
            "id": "ev_ext_user",
            "type": "user_message",
            "timestamp": 1_760_000_010_000i64,
            "user_message": { "content": "Follow-up sent from phone" }
        }));
        st.messages.push(json!({
            "id": "ev_asst_1",
            "type": "assistant_message",
            "timestamp": 1_760_000_020_000i64,
            "assistant_message": { "content": "Here is the Q4 summary." }
        }));
        st.messages.push(json!({
            "id": "ev_done",
            "type": "status_update",
            "timestamp": 1_760_000_021_000i64,
            "status_update": { "agent_status": "stopped" }
        }));
    }
    let working = handle
        .sync_conversation_once(
            &res.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(!working);

    let items = {
        let conn = open_database(&db_path).unwrap();
        TimelineRepository::fetch_before(&conn, &session_id, None, 100)
            .unwrap()
            .items
    };
    let user_items: Vec<_> = items
        .iter()
        .filter(|i| matches!(i.payload, TimelinePayload::UserMessage(_)))
        .collect();
    assert_eq!(
        user_items.len(),
        2,
        "echo dedup must prevent duplicate bubble"
    );
    let ext_origin = user_items[1]
        .provider_correlation_id
        .as_deref()
        .and_then(decode_cloud_message_origin);
    assert_eq!(
        ext_origin,
        Some((
            CloudAssistantMessageOrigin::ExternalApp,
            Some("Manus".to_string())
        ))
    );

    // 4. UnknownOutcome (502 on POST) MUST NEVER auto-retry; emits warning notice.
    let before_calls = mock_state.lock().unwrap().send_calls.load(Ordering::SeqCst);
    mock_state
        .lock()
        .unwrap()
        .fail_next_send_with_502
        .store(1, Ordering::SeqCst);
    let sent = handle
        .send_direct_message(
            &res.bot.id,
            Some(session_id.clone()),
            "Ambiguous post".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        mock_state.lock().unwrap().send_calls.load(Ordering::SeqCst),
        before_calls + 1,
        "ambiguous send must never auto-retry"
    );
    assert!(
        sent.iter()
            .any(|i| matches!(i.payload, TimelinePayload::SystemNotice(_)))
    );

    // 5. Multi-conversation list & open works cleanly.
    let convs = handle
        .list_conversations(&res.account.account_id)
        .await
        .unwrap();
    assert!(
        convs
            .iter()
            .any(|c| c.remote_conversation_id == "task_research_1")
    );
    let opened = handle
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: res.account.account_id.clone(),
            remote_conversation_id: Some("task_research_1".to_string()),
            session_id: None,
            title: Some("Research Desk".to_string()),
            preserve_archived: false,
        })
        .await
        .unwrap();
    assert_eq!(
        opened.conversation.remote_conversation_id,
        "task_research_1"
    );
}

#[tokio::test]
async fn handoff_redaction_consent_once_only_approval_and_single_info_only_wake() {
    let mock_state = Arc::new(Mutex::new(MockManusState {
        expected_key: "sk-manus-key".to_string(),
        user_id: "usr_handoff".to_string(),
        ..Default::default()
    }));
    let url = spawn_mock_manus(Arc::clone(&mock_state)).await;
    let (_dir, db_path, handle, _events, wakes) = setup_test_service(Some(&url));

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("sk-manus-key".to_string()),
            display_name: Some("Manus".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    let (local_bot, local_session_id) = seed_local_bot(&db_path);

    // Even with an auto-approve grant, a secret-like token MUST force AwaitingConsent.
    handle
        .update_handoff_grant(CloudAssistantHandoffGrantRequest {
            source_bot_id: local_bot.id.clone(),
            target_account_id: connected.account.account_id.clone(),
            auto_approve_handoff: true,
            allow_in_routines: false,
            max_routine_runs_day: 5,
        })
        .unwrap();

    let held = handle
        .initiate_handoff(
            Some(local_bot.id.clone()),
            local_session_id.clone(),
            CloudAssistantHandoffOrigin::BotAutonomous,
            connected.bot.id.as_str(),
            "Verify Stripe API".to_string(),
            "Check account with key sk-proj-abcdefghijklmnopqrstuvwxyz1234".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::Primary,
            Some("idem_secret_1".to_string()),
        )
        .await
        .unwrap();
    assert_eq!(held.phase, CloudAssistantHandoffPhase::AwaitingConsent);
    assert!(held.redaction_warning);
    assert!(!held.outbound_prompt.contains("sk-proj-"));

    // Appears in Needs you as ApproveHandoffSend.
    let needs = handle
        .list_needs_you_entries(None, &HashMap::new())
        .unwrap();
    assert!(needs.iter().any(|e| {
        e.cloud_action
            .as_ref()
            .is_some_and(|c| c.kind == CloudAssistantNeedsYouKind::ApproveHandoffSend)
    }));

    // Owner edits prompt & approves SendOnce -> dispatches handoff.
    let dispatched = handle
        .resolve_handoff_consent(CloudAssistantResolveHandoffConsentRequest {
            handoff_id: held.handoff_id.clone(),
            decision: CloudAssistantHandoffConsentDecision::SendOnce,
            edited_prompt: Some("Check public Stripe webhook verification docs".to_string()),
        })
        .await
        .unwrap();
    assert_eq!(dispatched.phase, CloudAssistantHandoffPhase::Running);
    assert!(dispatched.bot_wait_id.is_some());

    // Remote requests a binary confirmation during delegated handoff -> must be once_only!
    {
        let mut st = mock_state.lock().unwrap();
        st.messages.push(json!({
            "id": "ev_wait_confirm",
            "type": "status_update",
            "timestamp": 1_760_000_050_000i64,
            "status_update": {
                "agent_status": "waiting",
                "status_detail": {
                    "waiting_for_event_id": "ask_mail_1",
                    "waiting_for_event_type": "gmailSendAction",
                    "waiting_description": "Send draft email to team"
                }
            }
        }));
    }
    let still_working = handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(still_working);

    let needs_after = handle
        .list_needs_you_entries(Some(&connected.bot.id), &HashMap::new())
        .unwrap();
    let approval_entry = needs_after
        .iter()
        .find(|e| {
            e.cloud_action
                .as_ref()
                .is_some_and(|c| c.kind == CloudAssistantNeedsYouKind::ApproveCloudAction)
        })
        .expect("ApproveCloudAction entry");
    let ca_payload = approval_entry.cloud_action.as_ref().unwrap();
    assert!(ca_payload.once_only);
    let ticket_id = ca_payload.ticket_id.clone().unwrap();

    handle
        .resolve_approval(CloudAssistantResolveApprovalRequest {
            ticket_id,
            option_id: "allow_once".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(mock_state.lock().unwrap().confirm_calls.len(), 1);

    // Remote completes -> handoff settles via CAS and fires InfoOnly wake ONCE.
    {
        let mut st = mock_state.lock().unwrap();
        st.messages.push(json!({
            "id": "ev_final_reply",
            "type": "assistant_message",
            "timestamp": 1_760_000_060_000i64,
            "assistant_message": { "content": "Stripe uses HMAC-SHA256 in Stripe-Signature." }
        }));
        st.messages.push(json!({
            "id": "ev_stopped",
            "type": "status_update",
            "timestamp": 1_760_000_061_000i64,
            "status_update": { "agent_status": "stopped" }
        }));
    }
    handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    // Second sync must NOT fire duplicate wake.
    handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            false,
        )
        .await
        .unwrap();

    let recorded_wakes = wakes.lock().unwrap();
    assert_eq!(recorded_wakes.len(), 1);
    assert_eq!(recorded_wakes[0].0, local_bot.id);
    assert_eq!(recorded_wakes[0].1, local_session_id);
    assert!(recorded_wakes[0].2.contains("Stripe uses HMAC-SHA256"));
    assert!(recorded_wakes[0].2.contains("authority=info_only"));
}

#[tokio::test]
async fn asleep_connector_skips_background_idle_polling_when_no_turn_in_flight() {
    struct SleepyConnector {
        reads: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl CloudAssistantConnector for SleepyConnector {
        fn summary(&self) -> CloudAssistantConnectorSummary {
            CloudAssistantConnectorSummary {
                connector_id: CloudAssistantConnectorId::parse("builtin:sleepy").unwrap(),
                display_name: "Sleepy".to_string(),
                description: "Test connector with asleep check".to_string(),
                description_locales: Default::default(),
                auth_kind: CloudAssistantAuthKind::ApiKey,
                capabilities: self.capabilities(),
                account_help_url: None,
                service_home_url: None,
                is_builtin: true,
                plugin_id: None,
                allowed_hosts: Vec::new(),
                oauth_connected: false,
                icon_data_uri: None,
                icon_light_data_uri: None,
                icon_dark_data_uri: None,
            }
        }
        fn capabilities(&self) -> CloudAssistantCapabilities {
            CloudAssistantCapabilities {
                asleep_check: true,
                ..Default::default()
            }
        }
        fn poll_profile(&self) -> CloudAssistantPollProfile {
            CloudAssistantPollProfile {
                turn_poll_ms: 500,
                idle_poll_ms: 0,
                long_turn_threshold_ms: 5_000,
            }
        }
        async fn verify_account(
            &self,
            _ctx: &CloudConnectorContext,
        ) -> Result<CloudRemoteAccountInfo, CloudConnectorError> {
            Ok(CloudRemoteAccountInfo {
                remote_account_id: "sleepy_user".to_string(),
                display_name: Some("Sleepy".to_string()),
                email: None,
            })
        }
        async fn list_conversations(
            &self,
            _ctx: &CloudConnectorContext,
        ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError> {
            Ok(Vec::new())
        }
        async fn read_conversation(
            &self,
            _ctx: &CloudConnectorContext,
            _remote_conversation_id: &str,
            _limit: usize,
        ) -> Result<CloudConversationRead, CloudConnectorError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            Ok(CloudConversationRead::default())
        }
        async fn send_message(
            &self,
            _ctx: &CloudConnectorContext,
            remote_conversation_id: Option<&str>,
            payload: CloudOutboundMessage,
        ) -> Result<CloudSendReceipt, CloudConnectorError> {
            Ok(CloudSendReceipt {
                remote_conversation_id: remote_conversation_id
                    .unwrap_or(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID)
                    .to_string(),
                remote_message_id: None,
                client_ref: payload.client_ref,
            })
        }
        async fn check_asleep(
            &self,
            _ctx: &CloudConnectorContext,
        ) -> Result<bool, CloudConnectorError> {
            Ok(true)
        }
    }

    let reads = Arc::new(AtomicUsize::new(0));
    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    handle.register_connector(Arc::new(SleepyConnector {
        reads: Arc::clone(&reads),
    }));

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:sleepy").unwrap(),
            api_key: Some("k".to_string()),
            display_name: None,
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    // Wait briefly for initial connect sync task if spawned, then reset read counter.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    reads.store(0, Ordering::SeqCst);

    // Idle tick while sleeping & no asking_in_flight -> MUST NOT read!
    let synced = handle.poll_idle_tick_once().await.unwrap();
    assert_eq!(synced, 0);
    assert_eq!(reads.load(Ordering::SeqCst), 0);

    // Crash recovery: if asking_in_flight = true, idle tick MUST override asleep guard.
    {
        let mut conn = open_database(&db_path).unwrap();
        CloudAssistantRepository::update_conversation_sync_flags(
            &mut conn,
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            None,
            Some(true),
            None,
            None,
            None,
        )
        .unwrap();
    }
    let synced_after = handle.poll_idle_tick_once().await.unwrap();
    assert_eq!(synced_after, 1);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn manus_attachment_fetcher_blocks_ssrf_targets() {
    let connector = ManusConnector::new();
    let ctx = CloudConnectorContext {
        account_id: vibex_core::CloudAssistantAccountId::new(),
        api_key: Some("k".to_string()),
        meta_json: "{}".to_string(),
    };
    let err = connector
        .fetch_attachment(&ctx, "http://127.0.0.1:8080/secret", 1024)
        .await
        .unwrap_err();
    assert!(matches!(err, CloudConnectorError::SsrfBlocked(_)));
    let err2 = connector
        .fetch_attachment(&ctx, "https://169.254.169.254/latest/meta-data", 1024)
        .await
        .unwrap_err();
    assert!(matches!(err2, CloudConnectorError::SsrfBlocked(_)));
}

#[tokio::test]
async fn plugin_cloud_assistant_lifecycle_sync_enable_disable_advisory_and_uninstall() {
    use vibex_config_switch::ProviderConfigService;
    use vibex_core::{
        InstalledPlugin, PluginAutoUpdatePolicy, PluginCapabilities, PluginCategory,
        PluginCloudAssistantAuthConfig, PluginCloudAssistantContribution,
        PluginCloudAssistantExecution, PluginCloudAssistantExecutionKind, PluginContributes,
        PluginHttpRule, PluginId, PluginLifecycleState, PluginManifest, PluginNetworkCapabilities,
        PluginSourceKind, PluginTrustTier, VibexError, VibexUseDynamicToolFuture,
        VibexUseToolDefinition,
    };
    use vibex_db::PluginRepository;

    use crate::catalog::RuntimeOptionCatalogService;
    use crate::vibex_use::{PluginAgentToolRuntime, VibexUseService};
    use crate::{SessionGroupPresentationBridge, SidebarOrganizationBridge};

    struct MockPluginToolRuntime {
        calls: Arc<Mutex<Vec<(String, Value)>>>,
        messages: Arc<Mutex<Vec<Value>>>,
    }

    impl PluginAgentToolRuntime for MockPluginToolRuntime {
        fn list_exposed_tools(&self) -> Vec<VibexUseToolDefinition> {
            Vec::new()
        }

        fn invoke_tool<'a>(
            &'a self,
            tool_name: &'a str,
            arguments: Value,
        ) -> VibexUseDynamicToolFuture<'a> {
            let tool = tool_name.to_string();
            let calls = Arc::clone(&self.calls);
            let messages = Arc::clone(&self.messages);
            Box::pin(async move {
                calls
                    .lock()
                    .unwrap()
                    .push((tool.clone(), arguments.clone()));
                if tool.ends_with("_verify_account") {
                    if arguments.get("apiKey").and_then(Value::as_str) != Some("plug-secret-ok") {
                        return Err(VibexError::permission(
                            "unauthorized",
                            "401 invalid API key",
                        ));
                    }
                    return Ok(Some(json!({
                        "remoteAccountId": "plug_user_99",
                        "displayName": "Acme Research",
                        "email": "ops@acme.example"
                    })));
                }
                if tool.ends_with("_list_conversations") {
                    return Ok(Some(json!({
                        "conversations": [
                            { "remoteConversationId": "main", "title": "Main Desk" }
                        ]
                    })));
                }
                if tool.ends_with("_send_message") {
                    let text = arguments
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let client_ref = arguments.get("clientRef").cloned().unwrap_or(Value::Null);
                    let mut guard = messages.lock().unwrap();
                    guard.push(json!({
                        "remoteMessageId": "m_user_1",
                        "kind": "user",
                        "text": text,
                        "clientRef": client_ref
                    }));
                    guard.push(json!({
                        "remoteMessageId": "m_asst_1",
                        "kind": "assistant",
                        "text": "Plugin cloud research complete."
                    }));
                    return Ok(Some(json!({
                        "remoteConversationId": "main",
                        "remoteMessageId": "m_user_1",
                        "clientRef": client_ref
                    })));
                }
                if tool.ends_with("_read_conversation") {
                    let guard = messages.lock().unwrap().clone();
                    return Ok(Some(json!({
                        "working": false,
                        "messages": guard,
                        "approvals": []
                    })));
                }
                Err(VibexError::validation(
                    "unknown_tool",
                    format!("unexpected tool {tool}"),
                ))
            })
        }
    }

    let dir = TempDir::new().unwrap();
    let home_dir = dir.path().join("home");
    std::fs::create_dir_all(&home_dir).unwrap();
    let db_path = dir.path().join("plugin-cloud.sqlite");
    {
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
    }
    let manager = Arc::new(AgentManager::new(&db_path).unwrap());
    let catalog = Arc::new(RuntimeOptionCatalogService::new(
        manager.clone(),
        ProviderConfigService::new(&db_path),
    ));
    let vibex_use = VibexUseService::new(
        &db_path,
        "plugin-cloud-test",
        manager.clone(),
        catalog,
        SessionGroupPresentationBridge::new(),
        SidebarOrganizationBridge::new(),
        1,
    );
    vibex_use.set_home_dir(home_dir.clone());
    let tool_calls = Arc::new(Mutex::new(Vec::new()));
    let tool_messages = Arc::new(Mutex::new(Vec::new()));
    vibex_use.attach_plugin_tools(Arc::new(MockPluginToolRuntime {
        calls: Arc::clone(&tool_calls),
        messages: Arc::clone(&tool_messages),
    }));

    let handle = CloudAssistantHandle::new(home_dir.clone(), db_path.clone(), manager.clone());
    handle.attach_vibex_use(&vibex_use);

    let plugin_id = PluginId::parse("acme.research-connector").unwrap();
    let now = unix_timestamp_ms();
    let manifest = PluginManifest {
        schema_version: vibex_core::PLUGIN_MANIFEST_SCHEMA_VERSION.to_string(),
        api_version: Some("1".to_string()),
        id: plugin_id.clone(),
        slug: "research-connector".to_string(),
        name: "Acme Research Connector".to_string(),
        name_locales: Default::default(),
        version: "1.0.0".to_string(),
        min_vibex_version: "0.2.0".to_string(),
        nsh_runtime_version: None,
        publisher: "acme".to_string(),
        license: "MIT".to_string(),
        description: "Cloud assistant connector plugin".to_string(),
        description_locales: Default::default(),
        readme_locales: Default::default(),
        screenshots: Vec::new(),
        category: PluginCategory::Connector,
        tags: vec!["cloud-assistant".to_string()],
        icon: None,
        icon_light: None,
        icon_dark: None,
        homepage: None,
        repository: None,
        capabilities: PluginCapabilities {
            network: PluginNetworkCapabilities {
                http: vec![PluginHttpRule {
                    host: "api.acme-research.example".to_string(),
                    methods: vec!["GET".to_string(), "POST".to_string()],
                    path_prefixes: vec!["/v1/".to_string()],
                }],
                ..Default::default()
            },
            ..Default::default()
        },
        contributes: PluginContributes {
            cloud_assistants: vec![PluginCloudAssistantContribution {
                id: "research-desk".to_string(),
                display_name: "Acme Research".to_string(),
                description: "Hosted research assistant".to_string(),
                icon: None,
                auth: PluginCloudAssistantAuthConfig {
                    kind: CloudAssistantAuthKind::ApiKey,
                    oauth_ref: None,
                    key_header: None,
                    account_help_url: Some("https://acme-research.example/keys".to_string()),
                    service_home_url: Some("https://acme-research.example".to_string()),
                },
                capabilities: CloudAssistantCapabilities {
                    list_conversations: true,
                    ..Default::default()
                },
                poll_profile: CloudAssistantPollProfile::default(),
                execution: PluginCloudAssistantExecution {
                    runtime: PluginCloudAssistantExecutionKind::PluginTool,
                    mcp_server_id: None,
                    verify_account_tool: "verify_account".to_string(),
                    list_conversations_tool: Some("list_conversations".to_string()),
                    read_conversation_tool: "read_conversation".to_string(),
                    send_message_tool: "send_message".to_string(),
                    cancel_turn_tool: None,
                    resolve_approval_tool: None,
                    check_asleep_tool: None,
                    download_attachment_tool: None,
                },
            }],
            ..Default::default()
        },
    };
    let installed_plugin = InstalledPlugin {
        plugin_id: plugin_id.clone(),
        slug: "acme-research-connector".to_string(),
        display_name: "Acme Research Connector".to_string(),
        source_kind: PluginSourceKind::LocalDirectory,
        trust_tier: PluginTrustTier::Community,
        category: PluginCategory::Connector,
        lifecycle_state: PluginLifecycleState::Enabled,
        installed_version: "1.0.0".to_string(),
        pinned_version: None,
        auto_update_policy: PluginAutoUpdatePolicy::Default,
        expose_tools_to_agents: false,
        idle_keep_forever: false,
        source_uri: None,
        created_by_session_id: None,
        active_content_sha256: "abc123".to_string(),
        manifest,
        last_used_at_ms: None,
        last_error_code: None,
        last_error_message: None,
        installed_at_ms: now,
        updated_at_ms: now,
    };
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::upsert_plugin(&conn, &installed_plugin).unwrap();
    }

    // 1. Sync registers the plugin connector alongside built-in Manus.
    let report = handle.sync_plugin_connectors().unwrap();
    assert_eq!(report.registered_connectors, 1);
    let connector_id =
        CloudAssistantConnectorId::plugin("acme.research-connector", "research-desk").unwrap();
    let summaries = handle.list_connectors();
    let plugin_summary = summaries
        .iter()
        .find(|s| s.connector_id == connector_id)
        .expect("plugin connector registered");
    assert!(!plugin_summary.is_builtin);
    assert_eq!(
        plugin_summary.plugin_id.as_deref(),
        Some("acme.research-connector")
    );
    assert_eq!(
        plugin_summary.allowed_hosts,
        vec!["api.acme-research.example".to_string()]
    );

    // 2. Connect account, send a direct message, and sync mirrored reply.
    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: connector_id.clone(),
            api_key: Some("plug-secret-ok".to_string()),
            display_name: None,
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    assert_eq!(
        connected.account.plugin_id.as_deref(),
        Some("acme.research-connector")
    );
    assert_eq!(connected.account.plugin_version.as_deref(), Some("1.0.0"));

    handle
        .send_direct_message(
            &connected.bot.id,
            connected.bot.home_session_id.clone(),
            "Summarize competitor pricing".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();
    handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();

    let home_sid = connected.bot.home_session_id.clone().unwrap();
    let conn = open_database(&db_path).unwrap();
    let page = TimelineRepository::fetch_before(&conn, &home_sid, None, 20).unwrap();
    assert!(page.items.iter().any(|item| matches!(
        &item.payload,
        TimelinePayload::AgentMessage(msg) if msg.text.contains("Plugin cloud research complete.")
    )));
    drop(conn);

    // 3. Disable plugin -> account transitions to Paused and connector unregistered.
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::set_lifecycle_state(
            &conn,
            &plugin_id,
            PluginLifecycleState::Disabled,
            None,
            None,
            unix_timestamp_ms(),
        )
        .unwrap();
    }
    let disabled_sync = handle.sync_plugin_connectors().unwrap();
    assert_eq!(disabled_sync.registered_connectors, 0);
    assert_eq!(disabled_sync.transitioned_accounts, 1);
    let acc = handle
        .list_accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == connected.account.account_id)
        .unwrap();
    assert_eq!(acc.connection_state, CloudAssistantConnectionState::Paused);

    // 4. Security advisory revocation -> account transitions to DisabledByAdvisory & dispatch blocked.
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::set_lifecycle_state(
            &conn,
            &plugin_id,
            PluginLifecycleState::DisabledByAdvisory,
            Some("security_advisory"),
            Some("CVE-2026-0001: upgrade to 1.0.1"),
            unix_timestamp_ms(),
        )
        .unwrap();
    }
    handle.sync_plugin_connectors().unwrap();
    let acc = handle
        .list_accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == connected.account.account_id)
        .unwrap();
    assert_eq!(
        acc.connection_state,
        CloudAssistantConnectionState::DisabledByAdvisory
    );
    let blocked_err = handle
        .send_direct_message(
            &connected.bot.id,
            Some(home_sid.clone()),
            "Should be blocked".to_string(),
            Vec::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(blocked_err.code, "cloud_assistant_advisory_disabled");

    // 5. Re-enable plugin -> account restores to Ready automatically.
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::set_lifecycle_state(
            &conn,
            &plugin_id,
            PluginLifecycleState::Enabled,
            None,
            None,
            unix_timestamp_ms(),
        )
        .unwrap();
    }
    handle.sync_plugin_connectors().unwrap();
    let acc = handle
        .list_accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == connected.account.account_id)
        .unwrap();
    assert_eq!(acc.connection_state, CloudAssistantConnectionState::Ready);

    // 6. Uninstall plugin -> account transitions to SignedOut while local timeline remains readable.
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::soft_delete_plugin(&conn, &plugin_id, unix_timestamp_ms()).unwrap();
    }
    handle.sync_plugin_connectors().unwrap();
    let acc = handle
        .list_accounts()
        .unwrap()
        .into_iter()
        .find(|a| a.account_id == connected.account.account_id)
        .unwrap();
    assert_eq!(
        acc.connection_state,
        CloudAssistantConnectionState::SignedOut
    );
    let conn = open_database(&db_path).unwrap();
    let preserved = TimelineRepository::fetch_before(&conn, &home_sid, None, 20).unwrap();
    assert!(preserved.items.iter().any(|item| matches!(
        &item.payload,
        TimelinePayload::AgentMessage(msg) if msg.text.contains("Plugin cloud research complete.")
    )));
}

#[tokio::test]
async fn plugin_cloud_assistant_mcp_http_bridge_calls_jsonrpc_tools_and_filters_unsafe_urls() {
    use vibex_core::{
        InstalledPlugin, PluginAutoUpdatePolicy, PluginCapabilities, PluginCategory,
        PluginCloudAssistantAuthConfig, PluginCloudAssistantContribution,
        PluginCloudAssistantExecution, PluginCloudAssistantExecutionKind, PluginContributes,
        PluginId, PluginLifecycleState, PluginManifest, PluginMcpServerContribution,
        PluginSourceKind, PluginTrustTier,
    };
    use vibex_db::PluginRepository;

    async fn mcp_handler(Json(body): Json<Value>) -> Json<Value> {
        let id = body.get("id").cloned().unwrap_or(json!(1));
        let tool_name = body
            .pointer("/params/name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let result = match tool_name {
            "ca_verify" => json!({
                "structuredContent": {
                    "remoteAccountId": "mcp_acct_1",
                    "displayName": "Hosted MCP Desk",
                    "email": "desk@mcp.example"
                }
            }),
            "ca_list" => json!({
                "content": [{
                    "type": "text",
                    "text": "{\"conversations\":[{\"id\":\"main\",\"title\":\"MCP Main\"}]}"
                }]
            }),
            "ca_send" => json!({
                "structuredContent": {
                    "remoteConversationId": "main",
                    "remoteMessageId": "mcp_msg_u1"
                }
            }),
            "ca_read" => json!({
                "structuredContent": {
                    "working": false,
                    "messages": [
                        {
                            "remoteMessageId": "mcp_msg_a1",
                            "kind": "assistant",
                            "text": "MCP JSON-RPC reply received."
                        }
                    ],
                    "approvals": [
                        {
                            "remoteAskId": "ask_mcp_1",
                            "remoteAskKind": "tool",
                            "title": "Approve external webhook",
                            "detail": "Send summary to webhook",
                            "options": [
                                { "optionId": "allow", "label": "Allow", "isDestructive": false }
                            ],
                            "externalUrl": "http://127.0.0.1:9999/internal"
                        }
                    ]
                }
            }),
            _ => {
                json!({ "isError": true, "content": [{ "type": "text", "text": "unknown tool" }] })
            }
        };
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        }))
    }

    let app = Router::new().route("/mcp", post(mcp_handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let mcp_url = format!("http://{addr}/mcp");

    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    let plugin_id = PluginId::parse("acme.mcp-desk").unwrap();
    let now = unix_timestamp_ms();
    let manifest = PluginManifest {
        schema_version: vibex_core::PLUGIN_MANIFEST_SCHEMA_VERSION.to_string(),
        api_version: Some("1".to_string()),
        id: plugin_id.clone(),
        slug: "mcp-desk".to_string(),
        name: "Acme MCP Desk".to_string(),
        name_locales: Default::default(),
        version: "0.3.0".to_string(),
        min_vibex_version: "0.2.0".to_string(),
        nsh_runtime_version: None,
        publisher: "acme".to_string(),
        license: "MIT".to_string(),
        description: "MCP Cloud Assistant".to_string(),
        description_locales: Default::default(),
        readme_locales: Default::default(),
        screenshots: Vec::new(),
        category: PluginCategory::Connector,
        tags: Vec::new(),
        icon: None,
        icon_light: None,
        icon_dark: None,
        homepage: None,
        repository: None,
        capabilities: PluginCapabilities::default(),
        contributes: PluginContributes {
            mcp_servers: vec![PluginMcpServerContribution {
                id: "desk-mcp".to_string(),
                display_name: "Desk MCP".to_string(),
                transport: "http".to_string(),
                command: None,
                args: Vec::new(),
                url: Some(mcp_url),
                env: Default::default(),
                headers: Default::default(),
                expose_to_agents_by_default: false,
            }],
            cloud_assistants: vec![PluginCloudAssistantContribution {
                id: "desk".to_string(),
                display_name: "Hosted MCP Desk".to_string(),
                description: "Layer 3 MCP connector".to_string(),
                icon: None,
                auth: PluginCloudAssistantAuthConfig {
                    kind: CloudAssistantAuthKind::PluginGuided,
                    oauth_ref: None,
                    key_header: None,
                    account_help_url: None,
                    service_home_url: Some("https://desk.acme.example".to_string()),
                },
                capabilities: CloudAssistantCapabilities {
                    list_conversations: true,
                    approvals: true,
                    ..Default::default()
                },
                poll_profile: CloudAssistantPollProfile::default(),
                execution: PluginCloudAssistantExecution {
                    runtime: PluginCloudAssistantExecutionKind::McpServer,
                    mcp_server_id: Some("desk-mcp".to_string()),
                    verify_account_tool: "ca_verify".to_string(),
                    list_conversations_tool: Some("ca_list".to_string()),
                    read_conversation_tool: "ca_read".to_string(),
                    send_message_tool: "ca_send".to_string(),
                    cancel_turn_tool: None,
                    resolve_approval_tool: Some("ca_approve".to_string()),
                    check_asleep_tool: None,
                    download_attachment_tool: None,
                },
            }],
            ..Default::default()
        },
    };
    let installed_plugin = InstalledPlugin {
        plugin_id: plugin_id.clone(),
        slug: "acme-mcp-desk".to_string(),
        display_name: "Acme MCP Desk".to_string(),
        source_kind: PluginSourceKind::LocalDirectory,
        trust_tier: PluginTrustTier::Community,
        category: PluginCategory::Connector,
        lifecycle_state: PluginLifecycleState::Enabled,
        installed_version: "0.3.0".to_string(),
        pinned_version: None,
        auto_update_policy: PluginAutoUpdatePolicy::Default,
        expose_tools_to_agents: false,
        idle_keep_forever: false,
        source_uri: None,
        created_by_session_id: None,
        active_content_sha256: "def456".to_string(),
        manifest,
        last_used_at_ms: None,
        last_error_code: None,
        last_error_message: None,
        installed_at_ms: now,
        updated_at_ms: now,
    };
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::upsert_plugin(&conn, &installed_plugin).unwrap();
    }

    handle.sync_plugin_connectors().unwrap();
    let connector_id = CloudAssistantConnectorId::plugin("acme.mcp-desk", "desk").unwrap();

    // PluginGuided connects without requiring an API key.
    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id,
            api_key: None,
            display_name: None,
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    assert_eq!(connected.account.remote_account_id, "mcp_acct_1");

    handle
        .send_direct_message(
            &connected.bot.id,
            connected.bot.home_session_id.clone(),
            "Run remote MCP job".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();
    handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();

    let conn = open_database(&db_path).unwrap();
    let approvals = CloudAssistantRepository::list_pending_approval_tickets(
        &conn,
        Some(&connected.account.account_id),
    )
    .unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].title, "Approve external webhook");
    // Unsafe loopback externalUrl from plugin MUST be stripped!
    assert_eq!(approvals[0].external_url, None);
}

#[tokio::test]
async fn routine_delegation_enforces_opt_in_redaction_and_daily_quota_cap() {
    let state = Arc::new(Mutex::new(MockManusState {
        expected_key: "routine-key".to_string(),
        user_id: "usr_routine_1".to_string(),
        ..Default::default()
    }));
    let base_url = spawn_mock_manus(Arc::clone(&state)).await;
    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(Some(&base_url));

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("routine-key".to_string()),
            display_name: Some("Manus Routine".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    let (local_bot, local_session_id) = seed_local_bot(&db_path);

    // 1. Without explicit allow_in_routines grant -> rejected cleanly with typed code.
    let err = handle
        .initiate_handoff(
            Some(local_bot.id.clone()),
            local_session_id.clone(),
            CloudAssistantHandoffOrigin::RoutineRun,
            connected.bot.id.as_str(),
            "Daily news digest".to_string(),
            "Summarize AI tooling releases today".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::Primary,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "cloud_assistant_routine_not_authorized");

    // 2. Grant routine delegation with daily cap = 2.
    let saved_grant = handle
        .update_handoff_grant(CloudAssistantHandoffGrantRequest {
            source_bot_id: local_bot.id.clone(),
            target_account_id: connected.account.account_id.clone(),
            auto_approve_handoff: false,
            allow_in_routines: true,
            max_routine_runs_day: 2,
        })
        .unwrap();
    assert!(saved_grant.allow_in_routines);
    assert_eq!(saved_grant.max_routine_runs_day, 2);

    // 3. Routine handoff with embedded secret -> blocked with cloud_assistant_redaction_blocked.
    let redact_err = handle
        .initiate_handoff(
            Some(local_bot.id.clone()),
            local_session_id.clone(),
            CloudAssistantHandoffOrigin::RoutineRun,
            connected.bot.id.as_str(),
            "Leaked token".to_string(),
            "Check sk-proj-abcdefghijklmnopqrstuvwxyz1234567890".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::Primary,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(redact_err.code, "cloud_assistant_redaction_blocked");

    // 4. First 2 clean routine runs succeed and dispatch immediately.
    for idx in 1..=2 {
        let h = handle
            .initiate_handoff(
                Some(local_bot.id.clone()),
                local_session_id.clone(),
                CloudAssistantHandoffOrigin::RoutineRun,
                connected.bot.id.as_str(),
                format!("Digest #{idx}"),
                format!("Run daily check #{idx}"),
                String::new(),
                CloudAssistantHandoffConversationMode::Primary,
                None,
            )
            .await
            .unwrap();
        assert_eq!(h.phase, CloudAssistantHandoffPhase::Running);
    }

    // 5. Third run in the same 24h window hits daily quota cap cleanly.
    let quota_err = handle
        .initiate_handoff(
            Some(local_bot.id.clone()),
            local_session_id,
            CloudAssistantHandoffOrigin::RoutineRun,
            connected.bot.id.as_str(),
            "Digest #3".to_string(),
            "Run daily check #3".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::Primary,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(quota_err.code, "cloud_assistant_routine_budget_exceeded");
}

#[tokio::test]
async fn default_runtime_has_no_builtin_connectors_and_warm_stdio_mcp_expands_plugin_dir() {
    use vibex_core::{
        InstalledPlugin, PluginCapabilities, PluginCategory, PluginCloudAssistantAuthConfig,
        PluginCloudAssistantContribution, PluginCloudAssistantExecution,
        PluginCloudAssistantExecutionKind, PluginContributes, PluginId, PluginLifecycleState,
        PluginManifest, PluginMcpServerContribution, PluginSourceKind, PluginTrustTier,
        PluginVersionRecord,
    };
    use vibex_db::PluginRepository;

    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    // All Cloud Assistants (Manus, Muse, Dots, etc.) are user-installed Marketplace plugins.
    assert!(
        handle.list_connectors().is_empty(),
        "default runtime should not pre-register hardcoded built-in connectors"
    );

    // Install a local plugin backed by a warm stdio MCP script launched via `${pluginDir}`.
    let home_dir = db_path.parent().unwrap().join("home");
    let install_dir = home_dir.join("plugins").join("stdio-warm-test");
    let mcp_dir = install_dir.join("mcp");
    std::fs::create_dir_all(&mcp_dir).unwrap();
    let script_path = mcp_dir.join("echo-server.mjs");
    std::fs::write(
        &script_path,
        r#"
import readline from "node:readline";
let calls = 0;
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const msg = JSON.parse(trimmed);
  if (msg.method === "initialize") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: msg.id,
      result: { protocolVersion: "2024-11-05", capabilities: { tools: {} }, serverInfo: { name: "echo", version: "0.1.0" } }
    }) + "\n");
    return;
  }
  if (msg.method === "tools/call") {
    calls += 1;
    const tool = msg.params?.name;
    let payload = {};
    if (tool === "cloud_verify_account") {
      payload = { remoteAccountId: "acct_warm_1", displayName: "Warm Echo", email: "warm@example.com" };
    } else if (tool === "cloud_read_conversation") {
      payload = {
        working: false,
        messages: [{ remoteMessageId: `m_${calls}`, kind: "assistant", text: `pid=${process.pid} call=${calls} dir=${process.env.VIBEX_CLOUD_ACCOUNT_DIR ? "ok" : "missing"}` }],
        approvals: []
      };
    } else if (tool === "cloud_send_message") {
      payload = { remoteConversationId: "main", remoteMessageId: `u_${calls}` };
    }
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: msg.id,
      result: { structuredContent: payload }
    }) + "\n");
  }
});
"#,
    )
    .unwrap();

    let plugin_id = PluginId::parse("vibex-ai.stdio-warm-test").unwrap();
    let manifest = PluginManifest {
        schema_version: vibex_core::PLUGIN_MANIFEST_SCHEMA_VERSION.to_string(),
        api_version: Some("1".to_string()),
        id: plugin_id.clone(),
        slug: "stdio-warm-test".to_string(),
        name: "Stdio Warm Test".to_string(),
        name_locales: Default::default(),
        version: "0.1.0".to_string(),
        min_vibex_version: "0.2.0".to_string(),
        nsh_runtime_version: None,
        publisher: "vibex-ai".to_string(),
        license: "MIT".to_string(),
        description: "Warm stdio MCP test connector".to_string(),
        description_locales: Default::default(),
        readme_locales: Default::default(),
        category: PluginCategory::Connector,
        tags: vec!["cloud-assistant".to_string()],
        icon: None,
        icon_light: None,
        icon_dark: None,
        screenshots: Vec::new(),
        homepage: None,
        repository: None,
        contributes: PluginContributes {
            mcp_servers: vec![PluginMcpServerContribution {
                id: "warm-bridge".to_string(),
                display_name: "Warm Bridge".to_string(),
                transport: "stdio".to_string(),
                command: Some("node".to_string()),
                args: vec!["${pluginDir}/mcp/echo-server.mjs".to_string()],
                url: None,
                env: Default::default(),
                headers: Default::default(),
                expose_to_agents_by_default: false,
            }],
            cloud_assistants: vec![PluginCloudAssistantContribution {
                id: "warm".to_string(),
                display_name: "Warm".to_string(),
                description: "Warm stdio connector".to_string(),
                icon: None,
                auth: PluginCloudAssistantAuthConfig {
                    kind: CloudAssistantAuthKind::PluginGuided,
                    oauth_ref: None,
                    key_header: None,
                    account_help_url: None,
                    service_home_url: None,
                },
                capabilities: CloudAssistantCapabilities {
                    list_conversations: false,
                    create_conversation: false,
                    image_input: false,
                    attachment_download: true,
                    approvals: false,
                    cancel_turn: false,
                    subtasks: false,
                    asleep_check: false,
                    live_status_stream: false,
                },
                poll_profile: CloudAssistantPollProfile::default(),
                execution: PluginCloudAssistantExecution {
                    runtime: PluginCloudAssistantExecutionKind::McpServer,
                    mcp_server_id: Some("warm-bridge".to_string()),
                    verify_account_tool: "cloud_verify_account".to_string(),
                    list_conversations_tool: None,
                    read_conversation_tool: "cloud_read_conversation".to_string(),
                    send_message_tool: "cloud_send_message".to_string(),
                    cancel_turn_tool: None,
                    resolve_approval_tool: None,
                    check_asleep_tool: None,
                    download_attachment_tool: None,
                },
            }],
            ..Default::default()
        },
        capabilities: PluginCapabilities::default(),
    };

    let now = unix_timestamp_ms();
    let conn = open_database(&db_path).unwrap();
    PluginRepository::upsert_plugin(
        &conn,
        &InstalledPlugin {
            plugin_id: plugin_id.clone(),
            slug: "stdio-warm-test".to_string(),
            display_name: "Stdio Warm Test".to_string(),
            source_kind: PluginSourceKind::LocalDirectory,
            trust_tier: PluginTrustTier::Official,
            category: PluginCategory::Connector,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: "0.1.0".to_string(),
            pinned_version: None,
            auto_update_policy: Default::default(),
            expose_tools_to_agents: false,
            idle_keep_forever: false,
            source_uri: Some(install_dir.to_string_lossy().into_owned()),
            created_by_session_id: None,
            active_content_sha256: "a".repeat(64),
            manifest: manifest.clone(),
            last_used_at_ms: None,
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: now,
            updated_at_ms: now,
        },
    )
    .unwrap();
    PluginRepository::upsert_version(
        &conn,
        &PluginVersionRecord {
            plugin_id: plugin_id.clone(),
            version: "0.1.0".to_string(),
            content_sha256: "a".repeat(64),
            install_dir: install_dir.to_string_lossy().into_owned(),
            signature_verified: true,
            manifest,
            installed_at_ms: now,
        },
    )
    .unwrap();
    drop(conn);

    let report = handle.sync_plugin_connectors().unwrap();
    assert_eq!(report.registered_connectors, 1);

    let connector_id = CloudAssistantConnectorId::plugin(plugin_id.as_str(), "warm").unwrap();
    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id,
            api_key: None,
            display_name: Some("Warm Bot".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    assert_eq!(
        connected.account.account_email.as_deref(),
        Some("warm@example.com")
    );

    // Two consecutive syncs reuse the SAME warm stdio child process (same PID, incrementing calls >= 3).
    handle
        .retry_sync(&connected.account.account_id)
        .await
        .unwrap();
    handle
        .retry_sync(&connected.account.account_id)
        .await
        .unwrap();
    let conn = open_database(&db_path).unwrap();
    let page = TimelineRepository::fetch_before(
        &conn,
        connected.bot.home_session_id.as_ref().unwrap(),
        None,
        50,
    )
    .unwrap();
    let agent_texts: Vec<&str> = page
        .items
        .iter()
        .filter_map(|item| match &item.payload {
            TimelinePayload::AgentMessage(msg) => Some(msg.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        agent_texts.len() >= 2,
        "expected at least 2 synced messages from warm stdio MCP, got: {agent_texts:?}"
    );
    let pids: std::collections::HashSet<&str> = agent_texts
        .iter()
        .filter_map(|t| t.split_whitespace().find(|tok| tok.starts_with("pid=")))
        .collect();
    assert_eq!(
        pids.len(),
        1,
        "warm stdio MCP process should keep the same PID across calls: {agent_texts:?}"
    );
    assert!(
        agent_texts
            .iter()
            .any(|t| t.contains("call=3") && t.contains("dir=ok")),
        "warm stdio MCP process should preserve in-process counter and isolated dir: {agent_texts:?}"
    );
}

#[test]
fn decode_outbound_images_infers_mime_and_resolves_file_uri_with_special_chars() {
    let dir = TempDir::new().unwrap();
    let img_path = dir.path().join("shot #1 (test).png");
    std::fs::write(&img_path, b"\x89PNG\r\n\x1a\nfake-png").unwrap();

    let att = vibex_core::MessageAttachment {
        label: "shot #1 (test).png".to_string(),
        mime_type: None,
        uri: Some(format!("file://{}", img_path.display())),
        inline_text_offset: None,
    };
    let decoded = super::decode_outbound_images(&[att], true).unwrap();
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].mime_type, "image/png");
    assert_eq!(decoded[0].filename.as_deref(), Some("shot #1 (test).png"));
    assert_eq!(decoded[0].bytes, b"\x89PNG\r\n\x1a\nfake-png");
}

#[tokio::test]
async fn cloud_bot_sets_empty_soul_sha_and_tracks_running_session_state() {
    let state = Arc::new(Mutex::new(MockManusState {
        expected_key: "valid-key".to_string(),
        user_id: "usr_state_1".to_string(),
        ..Default::default()
    }));
    let url = spawn_mock_manus(Arc::clone(&state)).await;
    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(Some(&url));

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("valid-key".to_string()),
            display_name: Some("Cloud State Bot".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();

    // Non-empty sha256 of empty content prevents false SOUL.md drift (! exclamation mark).
    assert_eq!(connected.bot.soul_sha256, vibex_bot::sha256_hex(b""));
    let home_sid = connected.bot.home_session_id.clone().unwrap();

    handle
        .send_direct_message(
            &connected.bot.id,
            Some(home_sid.clone()),
            "hello stream".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();

    let conn = open_database(&db_path).unwrap();
    let running_sess = SessionRepository::get(&conn, &home_sid).unwrap().unwrap();
    assert_eq!(running_sess.state, AgentSessionState::Running);
    drop(conn);

    // Canceling the turn returns the mirrored session to Idle immediately.
    handle
        .cancel_turn(&connected.account.account_id, Some(&home_sid))
        .await
        .unwrap();
    let conn = open_database(&db_path).unwrap();
    let idle_sess = SessionRepository::get(&conn, &home_sid).unwrap().unwrap();
    assert_eq!(idle_sess.state, AgentSessionState::Idle);
}

#[tokio::test]
async fn plugin_connector_summary_inherits_plugin_i18n_description_and_logo_assets() {
    use std::collections::BTreeMap;
    use vibex_core::{
        InstalledPlugin, PluginCapabilities, PluginCategory, PluginCloudAssistantAuthConfig,
        PluginCloudAssistantContribution, PluginCloudAssistantExecution,
        PluginCloudAssistantExecutionKind, PluginContributes, PluginId, PluginLifecycleState,
        PluginManifest, PluginMcpServerContribution, PluginSourceKind, PluginTrustTier,
        PluginVersionRecord,
    };
    use vibex_db::PluginRepository;

    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    let home_dir = db_path.parent().unwrap().join("home");
    let install_dir = home_dir.join("plugins").join("i18n-logo-connector");
    let assets_dir = install_dir.join("assets");
    std::fs::create_dir_all(&assets_dir).unwrap();
    let light_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="currentColor"/></svg>"#;
    let dark_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" fill="currentColor"/></svg>"#;
    std::fs::write(assets_dir.join("logo-light.svg"), light_svg).unwrap();
    std::fs::write(assets_dir.join("logo-dark.svg"), dark_svg).unwrap();

    let plugin_id = PluginId::parse("acme.i18n-logo").unwrap();
    let mut description_locales = BTreeMap::new();
    description_locales.insert(
        "zh-CN".to_string(),
        "支持多语言简介与图标的云端助手".to_string(),
    );
    description_locales.insert(
        "ja".to_string(),
        "多言語対応のクラウド接続プラグイン".to_string(),
    );

    let manifest = PluginManifest {
        schema_version: vibex_core::PLUGIN_MANIFEST_SCHEMA_VERSION.to_string(),
        api_version: Some("1".to_string()),
        id: plugin_id.clone(),
        slug: "i18n-logo-connector".to_string(),
        name: "Acme Cloud".to_string(),
        name_locales: Default::default(),
        version: "1.0.0".to_string(),
        min_vibex_version: "0.2.0".to_string(),
        nsh_runtime_version: None,
        publisher: "acme".to_string(),
        license: "MIT".to_string(),
        description: "Localized plugin description".to_string(),
        description_locales: description_locales.clone(),
        readme_locales: Default::default(),
        screenshots: Vec::new(),
        category: PluginCategory::Connector,
        tags: vec!["cloud-assistant".to_string()],
        icon: Some("assets/logo-light.svg".to_string()),
        icon_light: Some("assets/logo-light.svg".to_string()),
        icon_dark: Some("assets/logo-dark.svg".to_string()),
        homepage: None,
        repository: None,
        capabilities: PluginCapabilities::default(),
        contributes: PluginContributes {
            mcp_servers: vec![PluginMcpServerContribution {
                id: "bridge".to_string(),
                display_name: "Bridge".to_string(),
                transport: "http".to_string(),
                command: None,
                args: Vec::new(),
                url: Some("https://bridge.acme.example/mcp".to_string()),
                env: Default::default(),
                headers: Default::default(),
                expose_to_agents_by_default: false,
            }],
            cloud_assistants: vec![PluginCloudAssistantContribution {
                id: "main".to_string(),
                display_name: "Acme".to_string(),
                description: "Fallback contribution description".to_string(),
                icon: None,
                auth: PluginCloudAssistantAuthConfig {
                    kind: CloudAssistantAuthKind::PluginGuided,
                    oauth_ref: None,
                    key_header: None,
                    account_help_url: None,
                    service_home_url: None,
                },
                capabilities: CloudAssistantCapabilities::default(),
                poll_profile: CloudAssistantPollProfile::default(),
                execution: PluginCloudAssistantExecution {
                    runtime: PluginCloudAssistantExecutionKind::McpServer,
                    mcp_server_id: Some("bridge".to_string()),
                    verify_account_tool: "verify".to_string(),
                    list_conversations_tool: None,
                    read_conversation_tool: "read".to_string(),
                    send_message_tool: "send".to_string(),
                    cancel_turn_tool: None,
                    resolve_approval_tool: None,
                    check_asleep_tool: None,
                    download_attachment_tool: None,
                },
            }],
            ..Default::default()
        },
    };

    let now = unix_timestamp_ms();
    let conn = open_database(&db_path).unwrap();
    PluginRepository::upsert_plugin(
        &conn,
        &InstalledPlugin {
            plugin_id: plugin_id.clone(),
            slug: "i18n-logo-connector".to_string(),
            display_name: "Acme Cloud".to_string(),
            source_kind: PluginSourceKind::LocalDirectory,
            trust_tier: PluginTrustTier::Official,
            category: PluginCategory::Connector,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: "1.0.0".to_string(),
            pinned_version: None,
            auto_update_policy: Default::default(),
            expose_tools_to_agents: false,
            idle_keep_forever: false,
            source_uri: Some(install_dir.to_string_lossy().into_owned()),
            created_by_session_id: None,
            active_content_sha256: "b".repeat(64),
            manifest: manifest.clone(),
            last_used_at_ms: None,
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: now,
            updated_at_ms: now,
        },
    )
    .unwrap();
    PluginRepository::upsert_version(
        &conn,
        &PluginVersionRecord {
            plugin_id: plugin_id.clone(),
            version: "1.0.0".to_string(),
            content_sha256: "b".repeat(64),
            install_dir: install_dir.to_string_lossy().into_owned(),
            signature_verified: true,
            manifest,
            installed_at_ms: now,
        },
    )
    .unwrap();
    drop(conn);

    handle.sync_plugin_connectors().unwrap();
    let summary = handle
        .list_connectors()
        .into_iter()
        .find(|c| c.plugin_id.as_deref() == Some("acme.i18n-logo"))
        .expect("connector summary present");

    assert_eq!(summary.description, "Localized plugin description");
    assert_eq!(summary.description_locales, description_locales);
    assert!(
        summary
            .icon_for_theme(false)
            .is_some_and(|uri| uri.starts_with("data:image/svg+xml;base64,"))
    );
    assert!(
        summary
            .icon_for_theme(true)
            .is_some_and(|uri| uri.starts_with("data:image/svg+xml;base64,"))
    );
    assert_ne!(summary.icon_for_theme(false), summary.icon_for_theme(true));
}

#[tokio::test]
async fn connect_account_persists_custom_silhouette_and_hex_accent_color() {
    use vibex_core::{BotAvatarColor, BotAvatarKind, default_bot_silhouette};

    let state = Arc::new(Mutex::new(MockManusState {
        expected_key: "sk-avatar-key".to_string(),
        user_id: "usr_avatar_1".to_string(),
        ..Default::default()
    }));
    let url = spawn_mock_manus(Arc::clone(&state)).await;
    let (_dir, _db_path, handle, _events, _wakes) = setup_test_service(Some(&url));

    let mut custom = default_bot_silhouette();
    custom.id = "custom-cloud-buddy".to_string();
    custom.name = "Cloud Buddy".to_string();

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("sk-avatar-key".to_string()),
            display_name: Some("Cloud Buddy".to_string()),
            accent_color: Some("#FF6B6B".to_string()),
            custom_silhouette: Some(custom.clone()),
        })
        .await
        .unwrap();

    assert_eq!(
        connected.bot.avatar.tile_color,
        BotAvatarColor::Custom {
            r: 0xFF,
            g: 0x6B,
            b: 0x6B,
        }
    );
    match &connected.bot.avatar.kind {
        BotAvatarKind::Silhouette { spec } => {
            assert_eq!(spec.id, "custom-cloud-buddy");
            assert_eq!(spec.name, "Cloud Buddy");
        }
        other => panic!("expected Silhouette avatar kind, got {other:?}"),
    }

    // Invalid custom silhouette is rejected cleanly with typed validation error.
    let mut bad = default_bot_silhouette();
    bad.body_path = String::new();
    let err = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::builtin_manus(),
            api_key: Some("sk-avatar-key".to_string()),
            display_name: Some("Bad Avatar".to_string()),
            accent_color: None,
            custom_silhouette: Some(bad),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_bot_silhouette");
}

struct MockRoomConnector {
    connector_id: CloudAssistantConnectorId,
    create_conversation: bool,
    sent_requests: Mutex<Vec<(Option<String>, String)>>,
    conversations: Mutex<HashMap<String, Vec<CloudNormalizedMessage>>>,
    working_override: Mutex<Option<bool>>,
    next_conv_seq: std::sync::atomic::AtomicUsize,
}

impl MockRoomConnector {
    fn new(id: &str, create_conversation: bool) -> Self {
        Self {
            connector_id: CloudAssistantConnectorId::parse(id).unwrap(),
            create_conversation,
            sent_requests: Mutex::new(Vec::new()),
            conversations: Mutex::new(HashMap::new()),
            working_override: Mutex::new(Some(false)),
            next_conv_seq: std::sync::atomic::AtomicUsize::new(1),
        }
    }

    fn push_assistant_reply(&self, conv_id: &str, msg_id: &str, text: &str, streaming: bool) {
        self.conversations
            .lock()
            .unwrap()
            .entry(conv_id.to_string())
            .or_default()
            .push(CloudNormalizedMessage {
                remote_message_id: msg_id.to_string(),
                at_ms: Some(unix_timestamp_ms()),
                kind: CloudNormalizedMessageKind::Assistant {
                    text: text.to_string(),
                    attachments: Vec::new(),
                    streaming,
                    proactive: false,
                },
            });
    }
}

#[async_trait]
impl CloudAssistantConnector for MockRoomConnector {
    fn summary(&self) -> CloudAssistantConnectorSummary {
        CloudAssistantConnectorSummary {
            connector_id: self.connector_id.clone(),
            display_name: "Muse".to_string(),
            description: "Mock room connector".to_string(),
            description_locales: Default::default(),
            auth_kind: CloudAssistantAuthKind::ApiKey,
            capabilities: self.capabilities(),
            account_help_url: None,
            service_home_url: None,
            is_builtin: false,
            plugin_id: None,
            allowed_hosts: Vec::new(),
            oauth_connected: false,
            icon_data_uri: None,
            icon_light_data_uri: None,
            icon_dark_data_uri: None,
        }
    }

    fn capabilities(&self) -> CloudAssistantCapabilities {
        CloudAssistantCapabilities {
            create_conversation: self.create_conversation,
            ..Default::default()
        }
    }

    fn poll_profile(&self) -> CloudAssistantPollProfile {
        CloudAssistantPollProfile {
            turn_poll_ms: 60_000,
            idle_poll_ms: 60_000,
            long_turn_threshold_ms: 180_000,
        }
    }

    async fn verify_account(
        &self,
        _ctx: &CloudConnectorContext,
    ) -> Result<CloudRemoteAccountInfo, CloudConnectorError> {
        Ok(CloudRemoteAccountInfo {
            remote_account_id: "usr_room_1".to_string(),
            display_name: Some("Muse".to_string()),
            email: None,
        })
    }

    async fn list_conversations(
        &self,
        _ctx: &CloudConnectorContext,
    ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError> {
        Ok(Vec::new())
    }

    async fn read_conversation(
        &self,
        _ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        _limit: usize,
    ) -> Result<CloudConversationRead, CloudConnectorError> {
        let messages = self
            .conversations
            .lock()
            .unwrap()
            .get(remote_conversation_id)
            .cloned()
            .unwrap_or_default();
        let working = *self.working_override.lock().unwrap();
        Ok(CloudConversationRead {
            title: None,
            messages,
            working,
            approvals: Vec::new(),
        })
    }

    async fn send_message(
        &self,
        _ctx: &CloudConnectorContext,
        remote_conversation_id: Option<&str>,
        payload: CloudOutboundMessage,
    ) -> Result<CloudSendReceipt, CloudConnectorError> {
        self.sent_requests.lock().unwrap().push((
            remote_conversation_id.map(ToString::to_string),
            payload.text.clone(),
        ));
        let conv_id = match remote_conversation_id {
            Some(existing) => existing.to_string(),
            None => {
                let seq = self
                    .next_conv_seq
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("remote_room_conv_{seq}")
            }
        };
        self.conversations
            .lock()
            .unwrap()
            .entry(conv_id.clone())
            .or_default()
            .push(CloudNormalizedMessage {
                remote_message_id: format!("u_{}", TimelineItemId::new().as_str()),
                at_ms: Some(unix_timestamp_ms()),
                kind: CloudNormalizedMessageKind::User {
                    text: payload.text,
                    attachments: Vec::new(),
                    client_ref: payload.client_ref.clone(),
                },
            });
        Ok(CloudSendReceipt {
            remote_conversation_id: conv_id,
            remote_message_id: None,
            client_ref: payload.client_ref,
        })
    }
}

#[tokio::test]
async fn room_handoff_delivers_reply_to_room_without_stale_capture_or_dm_leakage() {
    let (_dir, db_path, handle, events, wakes, room_deliveries) =
        setup_test_service_with_rooms(None);
    let connector = Arc::new(MockRoomConnector::new("builtin:muse-single", false));
    // Pre-populate an earlier DM assistant reply on `primary` to verify the new
    // room handoff never prematurely settles with stale DM replies.
    connector.push_assistant_reply(
        CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        "old_dm_reply",
        "Earlier standalone DM message",
        false,
    );
    *connector.working_override.lock().unwrap() = None;
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-single").unwrap(),
            api_key: Some("sk-muse".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    // Initial sync brings in the stale earlier DM reply.
    let _ = handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            false,
        )
        .await
        .unwrap();

    let (local_bot, local_session_id) = seed_local_bot(&db_path);
    handle
        .update_handoff_grant(CloudAssistantHandoffGrantRequest {
            source_bot_id: local_bot.id.clone(),
            target_account_id: connected.account.account_id.clone(),
            auto_approve_handoff: true,
            allow_in_routines: false,
            max_routine_runs_day: 5,
        })
        .unwrap();

    let handoff = handle
        .initiate_room_handoff(
            Some(local_bot.id.clone()),
            local_session_id.clone(),
            "room_poetry_1".to_string(),
            CloudAssistantHandoffOrigin::RoomTurn,
            connected.bot.id.as_str(),
            "Room Poetry: @Muse".to_string(),
            "Write a short poem about a warm winter drink.".to_string(),
            "- Owner: Ask Muse to write a poem".to_string(),
            CloudAssistantHandoffConversationMode::NewIfSupported,
            None,
        )
        .await
        .unwrap();
    assert_eq!(handoff.phase, CloudAssistantHandoffPhase::Running);
    assert_eq!(handoff.source_room_id.as_deref(), Some("room_poetry_1"));
    assert!(events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        BotEvent::RoomReplyStreaming { room_id, bot_id, .. }
            if room_id == "room_poetry_1" && *bot_id == connected.bot.id
    )));

    // First poll with `working: None` and no new assistant reply MUST keep waiting
    // rather than grabbing "Earlier standalone DM message" or settling empty.
    let still_working = handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(still_working);
    assert!(room_deliveries.lock().unwrap().is_empty());

    // Streaming chunk updates the room live without settling prematurely.
    connector.push_assistant_reply(
        CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        "poem_reply_1",
        "Steam rises softly by the window...",
        true,
    );
    let still_working = handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(still_working);
    assert!(room_deliveries.lock().unwrap().is_empty());

    // Final non-streaming update settles the room handoff and delivers straight to the room.
    {
        let mut convs = connector.conversations.lock().unwrap();
        let msgs = convs
            .get_mut(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID)
            .unwrap();
        msgs.last_mut().unwrap().kind = CloudNormalizedMessageKind::Assistant {
            text: "The last warm cup of the year, glowing by the old window.".to_string(),
            attachments: Vec::new(),
            streaming: false,
            proactive: false,
        };
    }
    let still_working = handle
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(!still_working);

    let deliveries = room_deliveries.lock().unwrap().clone();
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].0, "room_poetry_1");
    assert_eq!(deliveries[0].1.phase, CloudAssistantHandoffPhase::Completed);
    assert_eq!(
        deliveries[0].2.as_deref(),
        Some("The last warm cup of the year, glowing by the old window.")
    );
    // Private DM of the delegating local Bot MUST NOT be woken or polluted with handoff cards.
    assert!(wakes.lock().unwrap().is_empty());
    let conn = open_database(&db_path).unwrap();
    let dm_items = TimelineRepository::fetch_before(&conn, &local_session_id, None, 20)
        .unwrap()
        .items;
    assert!(dm_items.is_empty());
}

#[tokio::test]
async fn room_handoff_uses_dedicated_conversation_when_create_conversation_supported() {
    let (_dir, db_path, handle, _events, _wakes, room_deliveries) =
        setup_test_service_with_rooms(None);
    let connector = Arc::new(MockRoomConnector::new("builtin:muse-multi", true));
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-multi").unwrap(),
            api_key: Some("sk-muse-multi".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    let (local_bot, local_session_id) = seed_local_bot(&db_path);
    handle
        .update_handoff_grant(CloudAssistantHandoffGrantRequest {
            source_bot_id: local_bot.id.clone(),
            target_account_id: connected.account.account_id.clone(),
            auto_approve_handoff: true,
            allow_in_routines: false,
            max_routine_runs_day: 5,
        })
        .unwrap();

    // Turn 1 in room_iso_1 -> must pass `None` to create a dedicated remote conversation.
    let h1 = handle
        .initiate_room_handoff(
            Some(local_bot.id.clone()),
            local_session_id.clone(),
            "room_iso_1".to_string(),
            CloudAssistantHandoffOrigin::RoomTurn,
            connected.bot.id.as_str(),
            "Room Iso: @Muse".to_string(),
            "Draft a haiku".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::NewIfSupported,
            None,
        )
        .await
        .unwrap();
    let dedicated_conv = h1
        .remote_conversation_id
        .clone()
        .expect("dedicated remote conversation created");
    assert_ne!(dedicated_conv, CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID);
    assert_eq!(connector.sent_requests.lock().unwrap()[0].0, None);

    connector.push_assistant_reply(
        &dedicated_conv,
        "a_iso_1",
        "Winter cup steams bright.",
        false,
    );
    let _ = handle
        .sync_conversation_once(&connected.account.account_id, &dedicated_conv, true)
        .await
        .unwrap();

    // Standalone primary DM session MUST stay completely clean!
    let conn = open_database(&db_path).unwrap();
    let primary_sid = connected.bot.home_session_id.clone().unwrap();
    let primary_items = TimelineRepository::fetch_before(&conn, &primary_sid, None, 20)
        .unwrap()
        .items;
    assert!(
        primary_items.is_empty(),
        "primary DM should not receive room messages when create_conversation is supported"
    );

    // Turn 2 in the SAME room MUST reuse `dedicated_conv` for room continuity!
    let h2 = handle
        .initiate_room_handoff(
            Some(local_bot.id.clone()),
            local_session_id,
            "room_iso_1".to_string(),
            CloudAssistantHandoffOrigin::RoomTurn,
            connected.bot.id.as_str(),
            "Room Iso: @Muse".to_string(),
            "Write a second stanza".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::NewIfSupported,
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        h2.remote_conversation_id.as_deref(),
        Some(dedicated_conv.as_str())
    );
    assert_eq!(
        connector.sent_requests.lock().unwrap()[1].0.as_deref(),
        Some(dedicated_conv.as_str())
    );
    connector.push_assistant_reply(
        &dedicated_conv,
        "a_iso_2",
        "Snow fades on warm glass.",
        false,
    );
    let _ = handle
        .sync_conversation_once(&connected.account.account_id, &dedicated_conv, true)
        .await
        .unwrap();

    let deliveries = room_deliveries.lock().unwrap().clone();
    assert_eq!(deliveries.len(), 2);
    assert_eq!(
        deliveries[0].2.as_deref(),
        Some("Winter cup steams bright.")
    );
    assert_eq!(
        deliveries[1].2.as_deref(),
        Some("Snow fades on warm glass.")
    );
}

#[tokio::test]
async fn bot_handle_room_handoff_posts_cloud_reply_into_bot_room_messages() {
    use crate::DesktopRuntimeFacade;
    use vibex_core::{BotRoomReplyMode, BotRoomSenderKind, CreateBotRoomRequest};

    let dir = TempDir::new().unwrap();
    let config = crate::DesktopRuntimeConfig::isolated_test(dir.path().join("home"));
    let db_path = config.database_path.clone();
    let runtime = crate::DesktopRuntime::start(config).await.unwrap();
    let bots = runtime.bots();
    let cloud = runtime.cloud_assistants();
    let connector = Arc::new(MockRoomConnector::new("builtin:muse-e2e", false));
    cloud.register_connector(connector.clone());

    let (local_bot, local_session_id) = seed_local_bot(&db_path);
    let connected = cloud
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-e2e").unwrap(),
            api_key: Some("sk-muse-e2e".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();

    let room = bots
        .create_bot_room(CreateBotRoomRequest {
            title: "Poetry Club".to_string(),
            member_bot_ids: vec![local_bot.id.clone(), connected.bot.id.clone()],
            member_refs: None,
            lead_bot_id: Some(local_bot.id.clone()),
            group_id: None,
            reply_mode: Some(BotRoomReplyMode::MentionsOnly),
        })
        .unwrap();

    // 1. Without auto-approve grant, Bot -> Cloud room handoff pauses in AwaitingConsent,
    // then after owner approval delivers the cloud reply directly into bot_room_messages!
    let held = cloud
        .initiate_room_handoff(
            Some(local_bot.id.clone()),
            local_session_id,
            room.id.clone(),
            CloudAssistantHandoffOrigin::RoomTurn,
            connected.bot.id.as_str(),
            format!("Room {}: @Muse", room.title),
            "Write a poem about warm tea.".to_string(),
            String::new(),
            CloudAssistantHandoffConversationMode::NewIfSupported,
            None,
        )
        .await
        .unwrap();
    assert_eq!(held.phase, CloudAssistantHandoffPhase::AwaitingConsent);

    let running = cloud
        .resolve_handoff_consent(CloudAssistantResolveHandoffConsentRequest {
            handoff_id: held.handoff_id.clone(),
            decision: CloudAssistantHandoffConsentDecision::SendAndAlwaysAllow,
            edited_prompt: None,
        })
        .await
        .unwrap();
    assert_eq!(running.phase, CloudAssistantHandoffPhase::Running);

    connector.push_assistant_reply(
        CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        "poem_e2e_1",
        "Warm tea by the window light.",
        false,
    );
    let still_working = cloud
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(!still_working);

    let mut found_handoff_reply = false;
    for _ in 0..40 {
        let room_msgs = bots.list_bot_room_messages(&room.id, Some(20)).unwrap();
        if room_msgs.iter().any(|m| {
            m.sender_kind == BotRoomSenderKind::Bot
                && m.sender_bot_id.as_ref() == Some(&connected.bot.id)
                && m.text.contains("Warm tea by the window light.")
        }) {
            found_handoff_reply = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        found_handoff_reply,
        "Cloud Assistant reply must be inserted into bot_room_messages for the originating room"
    );

    // 2. Owner directly mentioning @Muse in the room routes through the unified durable
    // room handoff pipeline and posts the cloud reply straight into the room as well.
    let route_outcome = bots
        .route_bot_room_message(
            &room.id,
            "Owner",
            "@Muse Write one more line about winter.".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(route_outcome.target_bot_ids, vec![connected.bot.id.clone()]);

    connector.push_assistant_reply(
        CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        "poem_e2e_2",
        "Snow hushes the quiet courtyard.",
        false,
    );
    let still_working = cloud
        .sync_conversation_once(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
            true,
        )
        .await
        .unwrap();
    assert!(!still_working);

    let mut found_direct_reply = false;
    for _ in 0..40 {
        let room_msgs = bots.list_bot_room_messages(&room.id, Some(20)).unwrap();
        if room_msgs.iter().any(|m| {
            m.sender_kind == BotRoomSenderKind::Bot
                && m.sender_bot_id.as_ref() == Some(&connected.bot.id)
                && m.text.contains("Snow hushes the quiet courtyard.")
        }) {
            found_direct_reply = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        found_direct_reply,
        "Direct @CloudBot room mention reply must also land in bot_room_messages"
    );

    let _ = runtime.shutdown().await;
}

#[tokio::test]
async fn plugin_cloud_assistant_materializes_image_attachments_and_orders_chronologically() {
    use base64::Engine as _;
    use vibex_config_switch::ProviderConfigService;
    use vibex_core::{
        InstalledPlugin, PluginAutoUpdatePolicy, PluginCapabilities, PluginCategory,
        PluginCloudAssistantAuthConfig, PluginCloudAssistantContribution,
        PluginCloudAssistantExecution, PluginCloudAssistantExecutionKind, PluginContributes,
        PluginHttpRule, PluginId, PluginLifecycleState, PluginManifest, PluginNetworkCapabilities,
        PluginSourceKind, PluginTrustTier, VibexError, VibexUseDynamicToolFuture,
        VibexUseToolDefinition,
    };
    use vibex_db::PluginRepository;

    use crate::catalog::RuntimeOptionCatalogService;
    use crate::vibex_use::{PluginAgentToolRuntime, VibexUseService};
    use crate::{SessionGroupPresentationBridge, SidebarOrganizationBridge};

    // Valid RIFF/WEBP header payload (passes magic-byte sniffing as `image/webp`).
    let webp_bytes: Vec<u8> =
        b"RIFF\x12\x00\x00\x00WEBPVP8L\x06\x00\x00\x00\x2f\x00\x00\x00\x00\x00".to_vec();
    let webp_b64 = base64::engine::general_purpose::STANDARD.encode(&webp_bytes);
    // Valid PNG magic header + IHDR bytes (passes magic-byte sniffing as `image/png`).
    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE,
    ];
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    struct MockMediaPluginRuntime {
        messages: Arc<Mutex<Vec<Value>>>,
        download_calls: Arc<AtomicUsize>,
        webp_b64: String,
    }

    impl PluginAgentToolRuntime for MockMediaPluginRuntime {
        fn list_exposed_tools(&self) -> Vec<VibexUseToolDefinition> {
            Vec::new()
        }

        fn invoke_tool<'a>(
            &'a self,
            tool_name: &'a str,
            arguments: Value,
        ) -> VibexUseDynamicToolFuture<'a> {
            let tool = tool_name.to_string();
            let messages = Arc::clone(&self.messages);
            let download_calls = Arc::clone(&self.download_calls);
            let webp_b64 = self.webp_b64.clone();
            Box::pin(async move {
                if tool.ends_with("_verify_account") {
                    return Ok(Some(json!({
                        "remoteAccountId": "media_user_1",
                        "displayName": "Media Cloud"
                    })));
                }
                if tool.ends_with("_list_conversations") {
                    return Ok(Some(json!({
                        "conversations": [
                            { "remoteConversationId": "main", "title": "Main" }
                        ]
                    })));
                }
                if tool.ends_with("_read_conversation") {
                    let guard = messages.lock().unwrap().clone();
                    return Ok(Some(json!({
                        "working": false,
                        "messages": guard,
                        "approvals": []
                    })));
                }
                if tool.ends_with("_download_attachment") {
                    download_calls.fetch_add(1, Ordering::SeqCst);
                    let src = arguments
                        .get("source")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if src == "muse_file_42" {
                        return Ok(Some(json!({
                            "dataUrl": format!("data:image/webp;base64,{webp_b64}")
                        })));
                    }
                    return Err(VibexError::storage(
                        "attachment_not_found",
                        format!("unknown attachment {src}"),
                    ));
                }
                if tool.ends_with("_send_message") {
                    return Ok(Some(json!({
                        "remoteConversationId": "main",
                        "remoteMessageId": "m_user_send"
                    })));
                }
                Err(VibexError::validation(
                    "unknown_tool",
                    format!("unexpected tool {tool}"),
                ))
            })
        }
    }

    let dir = TempDir::new().unwrap();
    let home_dir = dir.path().join("home");
    std::fs::create_dir_all(&home_dir).unwrap();
    let db_path = dir.path().join("plugin-media.sqlite");
    {
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
    }
    let manager = Arc::new(AgentManager::new(&db_path).unwrap());
    let catalog = Arc::new(RuntimeOptionCatalogService::new(
        manager.clone(),
        ProviderConfigService::new(&db_path),
    ));
    let vibex_use = VibexUseService::new(
        &db_path,
        "plugin-media-test",
        manager.clone(),
        catalog,
        SessionGroupPresentationBridge::new(),
        SidebarOrganizationBridge::new(),
        1,
    );
    vibex_use.set_home_dir(home_dir.clone());

    let messages = Arc::new(Mutex::new(Vec::new()));
    let download_calls = Arc::new(AtomicUsize::new(0));
    vibex_use.attach_plugin_tools(Arc::new(MockMediaPluginRuntime {
        messages: Arc::clone(&messages),
        download_calls: Arc::clone(&download_calls),
        webp_b64: webp_b64.clone(),
    }));

    let handle = CloudAssistantHandle::new(home_dir.clone(), db_path.clone(), manager.clone());
    handle.attach_vibex_use(&vibex_use);

    let plugin_id = PluginId::parse("acme.media-connector").unwrap();
    let now = unix_timestamp_ms();
    let manifest = PluginManifest {
        schema_version: vibex_core::PLUGIN_MANIFEST_SCHEMA_VERSION.to_string(),
        api_version: Some("1".to_string()),
        id: plugin_id.clone(),
        slug: "media-connector".to_string(),
        name: "Acme Media Connector".to_string(),
        name_locales: Default::default(),
        version: "1.0.0".to_string(),
        min_vibex_version: "0.2.0".to_string(),
        nsh_runtime_version: None,
        publisher: "acme".to_string(),
        license: "MIT".to_string(),
        description: "Media cloud connector".to_string(),
        description_locales: Default::default(),
        readme_locales: Default::default(),
        screenshots: Vec::new(),
        category: PluginCategory::Connector,
        tags: vec!["cloud-assistant".to_string()],
        icon: None,
        icon_light: None,
        icon_dark: None,
        homepage: None,
        repository: None,
        capabilities: PluginCapabilities {
            network: PluginNetworkCapabilities {
                http: vec![PluginHttpRule {
                    host: "api.acme-media.example".to_string(),
                    methods: vec!["GET".to_string(), "POST".to_string()],
                    path_prefixes: vec!["/v1/".to_string()],
                }],
                ..Default::default()
            },
            ..Default::default()
        },
        contributes: PluginContributes {
            cloud_assistants: vec![PluginCloudAssistantContribution {
                id: "media-desk".to_string(),
                display_name: "Media Cloud".to_string(),
                description: "Hosted media assistant".to_string(),
                icon: None,
                auth: PluginCloudAssistantAuthConfig {
                    kind: CloudAssistantAuthKind::ApiKey,
                    oauth_ref: None,
                    key_header: None,
                    account_help_url: None,
                    service_home_url: None,
                },
                capabilities: CloudAssistantCapabilities {
                    list_conversations: true,
                    // Deliberately leave `attachment_download: false` in manifest to verify
                    // `PluginCloudAssistantBridge::capabilities()` auto-enables it when
                    // `download_attachment_tool` is declared.
                    attachment_download: false,
                    ..Default::default()
                },
                poll_profile: CloudAssistantPollProfile::default(),
                execution: PluginCloudAssistantExecution {
                    runtime: PluginCloudAssistantExecutionKind::PluginTool,
                    mcp_server_id: None,
                    verify_account_tool: "verify_account".to_string(),
                    list_conversations_tool: Some("list_conversations".to_string()),
                    read_conversation_tool: "read_conversation".to_string(),
                    send_message_tool: "send_message".to_string(),
                    cancel_turn_tool: None,
                    resolve_approval_tool: None,
                    check_asleep_tool: None,
                    download_attachment_tool: Some("download_attachment".to_string()),
                },
            }],
            ..Default::default()
        },
    };
    let installed_plugin = InstalledPlugin {
        plugin_id: plugin_id.clone(),
        slug: "acme-media-connector".to_string(),
        display_name: "Acme Media Connector".to_string(),
        source_kind: PluginSourceKind::LocalDirectory,
        trust_tier: PluginTrustTier::Community,
        category: PluginCategory::Connector,
        lifecycle_state: PluginLifecycleState::Enabled,
        installed_version: "1.0.0".to_string(),
        pinned_version: None,
        auto_update_policy: PluginAutoUpdatePolicy::Default,
        expose_tools_to_agents: false,
        idle_keep_forever: false,
        source_uri: None,
        created_by_session_id: None,
        active_content_sha256: "media123".to_string(),
        manifest,
        last_used_at_ms: None,
        last_error_code: None,
        last_error_message: None,
        installed_at_ms: now,
        updated_at_ms: now,
    };
    {
        let conn = open_database(&db_path).unwrap();
        PluginRepository::upsert_plugin(&conn, &installed_plugin).unwrap();
    }

    handle.sync_plugin_connectors().unwrap();
    let connector_id =
        CloudAssistantConnectorId::plugin("acme.media-connector", "media-desk").unwrap();
    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id,
            api_key: Some("media-key".to_string()),
            display_name: Some("Media Cloud".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();

    // 1. Return two messages in reverse chronological order (image at_ms=200 before text at_ms=100),
    // using alias fields (`fileName`, `contentType`, `fileId`) and an inline `dataBase64` image.
    {
        let mut guard = messages.lock().unwrap();
        guard.push(json!({
            "remoteMessageId": "m_img_1",
            "atMs": 200,
            "kind": "assistant",
            "text": "PeatBoy 头像",
            "attachments": [
                {
                    "fileName": "github-peatboy-avatar-hd-final.webp",
                    "contentType": "image/webp",
                    "fileId": "muse_file_42"
                }
            ]
        }));
        guard.push(json!({
            "remoteMessageId": "m_txt_1",
            "atMs": 100,
            "kind": "assistant",
            "text": "给你一张你的 PeatBoy 头像高清版。"
        }));
        guard.push(json!({
            "remoteMessageId": "m_inline_b64",
            "atMs": 300,
            "kind": "assistant",
            "text": "",
            "attachments": [
                {
                    "name": "inline-preview.png",
                    "mimeType": "image/png",
                    "dataBase64": png_b64
                }
            ]
        }));
    }

    handle
        .sync_conversation_once(&connected.account.account_id, "main", false)
        .await
        .unwrap();

    let conv = {
        let conn = open_database(&db_path).unwrap();
        CloudAssistantRepository::get_conversation(&conn, &connected.account.account_id, "main")
            .unwrap()
            .unwrap()
    };
    let read_agent_texts = || -> Vec<String> {
        let conn = open_database(&db_path).unwrap();
        TimelineRepository::fetch_before(&conn, &conv.session_id, None, 50)
            .unwrap()
            .items
            .into_iter()
            .filter_map(|item| match item.payload {
                TimelinePayload::AgentMessage(msg) => Some(msg.text),
                _ => None,
            })
            .collect()
    };

    let texts = read_agent_texts();
    assert_eq!(texts.len(), 3);
    // Chronological sort placed atMs=100 before atMs=200 before atMs=300.
    assert_eq!(texts[0], "给你一张你的 PeatBoy 头像高清版。");
    assert!(
        texts[1].contains("PeatBoy 头像")
            && texts[1].contains("![github-peatboy-avatar-hd-final.webp](<file://")
            && texts[1].contains(".webp>)"),
        "expected materialized markdown image embed, got: {}",
        texts[1]
    );
    assert!(
        !texts[1].contains("- github-peatboy-avatar-hd-final.webp (image/webp)"),
        "materialized image must not fall back to plain bullet text: {}",
        texts[1]
    );
    assert!(
        texts[2].contains("![inline-preview.png](<file://") && texts[2].contains(".png>)"),
        "expected inline base64 image to materialize locally, got: {}",
        texts[2]
    );
    assert_eq!(download_calls.load(Ordering::SeqCst), 1);

    // Verify cached files exist on disk under per-account attachments dir with exact bytes.
    let cache_dir = home_dir
        .join("cloud-assistants")
        .join(connected.account.account_id.as_str())
        .join("attachments");
    let cached_entries: Vec<_> = std::fs::read_dir(&cache_dir)
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(cached_entries.len(), 2);
    assert!(
        cached_entries
            .iter()
            .any(|e| std::fs::read(e.path()).unwrap() == webp_bytes)
    );
    assert!(
        cached_entries
            .iter()
            .any(|e| std::fs::read(e.path()).unwrap() == png_bytes)
    );

    // 2. Second sync reuses disk cache without invoking download_attachment_tool again.
    handle
        .sync_conversation_once(&connected.account.account_id, "main", false)
        .await
        .unwrap();
    assert_eq!(
        download_calls.load(Ordering::SeqCst),
        1,
        "cached attachment must not be re-downloaded on subsequent syncs"
    );

    // 3. Delayed source arrival (streaming message initially missing `fileId`, then finalized
    // with `fileId`) must self-heal in-place from bullet fallback to embedded Markdown image.
    {
        let mut guard = messages.lock().unwrap();
        guard.push(json!({
            "remoteMessageId": "m_delayed_img",
            "atMs": 400,
            "kind": "assistant",
            "streaming": true,
            "text": "Generating avatar",
            "attachments": [
                {
                    "name": "delayed.webp",
                    "mimeType": "image/webp"
                }
            ]
        }));
    }
    handle
        .sync_conversation_once(&connected.account.account_id, "main", true)
        .await
        .unwrap();
    let texts_streaming = read_agent_texts();
    assert_eq!(texts_streaming.len(), 4);
    assert!(texts_streaming[3].contains("- delayed.webp (image/webp)"));

    {
        let mut guard = messages.lock().unwrap();
        let last = guard.last_mut().unwrap();
        *last = json!({
            "remoteMessageId": "m_delayed_img",
            "atMs": 400,
            "kind": "assistant",
            "streaming": false,
            "text": "Generating avatar",
            "attachments": [
                {
                    "name": "delayed.webp",
                    "mimeType": "image/webp",
                    "fileId": "muse_file_42"
                }
            ]
        });
    }
    handle
        .sync_conversation_once(&connected.account.account_id, "main", true)
        .await
        .unwrap();
    let texts_final = read_agent_texts();
    assert_eq!(texts_final.len(), 4);
    assert!(
        texts_final[3].contains("![delayed.webp](<file://") && texts_final[3].contains(".webp>)"),
        "finalized message must replace fallback bullet with cached Markdown image: {}",
        texts_final[3]
    );
    assert!(!texts_final[3].contains("- delayed.webp (image/webp)"));

    // 4. Direct formatting helper check: public HTTPS image falls back to Markdown `![alt](<url>)`,
    // and when already present in text + cached locally, replaces the URL in-place without duplication.
    let https_att = super::CloudAttachment {
        name: "photo.png".to_string(),
        mime_type: "image/png".to_string(),
        source: Some("https://cdn.example.com/photo.png".to_string()),
    };
    let rendered_https = super::format_assistant_text_with_attachments(
        "Here you go:",
        std::slice::from_ref(&https_att),
        &HashMap::new(),
    );
    assert_eq!(
        rendered_https,
        "Here you go:\n\n![photo.png](<https://cdn.example.com/photo.png>)"
    );

    let mut local_map = HashMap::new();
    local_map.insert(
        "https://cdn.example.com/photo.png".to_string(),
        "file:///cache/photo.png".to_string(),
    );
    let rendered_replaced = super::format_assistant_text_with_attachments(
        "Look: ![photo](https://cdn.example.com/photo.png)",
        &[https_att],
        &local_map,
    );
    assert_eq!(
        rendered_replaced,
        "Look: ![photo](<file:///cache/photo.png>)"
    );
}

#[derive(Default)]
struct MockMultiThreadState {
    conversations: Vec<CloudRemoteConversation>,
    messages: HashMap<String, Vec<CloudNormalizedMessage>>,
    working: HashMap<String, bool>,
    approvals: HashMap<String, Vec<super::CloudPendingApproval>>,
    read_delay_ms: u64,
    read_calls: Vec<String>,
    list_calls: usize,
    /// Optional `(remote_id, trigger_after_list_calls, next_title)` simulating
    /// async remote title generation that finishes a short time after a turn.
    delayed_title_update: Option<(String, usize, String)>,
}

struct MockMultiThreadConnector {
    connector_id: CloudAssistantConnectorId,
    display_name: String,
    turn_poll_ms: u64,
    state: Arc<Mutex<MockMultiThreadState>>,
}

impl MockMultiThreadConnector {
    fn new(id: &str, display_name: &str, turn_poll_ms: u64) -> Self {
        Self {
            connector_id: CloudAssistantConnectorId::parse(id).unwrap(),
            display_name: display_name.to_string(),
            turn_poll_ms,
            state: Arc::new(Mutex::new(MockMultiThreadState::default())),
        }
    }

    fn set_conversations(&self, convs: Vec<CloudRemoteConversation>) {
        self.state.lock().unwrap().conversations = convs;
    }

    fn set_messages(&self, remote_id: &str, msgs: Vec<CloudNormalizedMessage>, working: bool) {
        let mut st = self.state.lock().unwrap();
        st.messages.insert(remote_id.to_string(), msgs);
        st.working.insert(remote_id.to_string(), working);
    }

    fn read_calls(&self) -> Vec<String> {
        self.state.lock().unwrap().read_calls.clone()
    }

    async fn wait_for_initial_sync(&self) {
        for _ in 0..100 {
            let done = {
                let st = self.state.lock().unwrap();
                st.list_calls >= 1 && st.read_calls.iter().any(|rid| rid == "main")
            };
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[async_trait]
impl CloudAssistantConnector for MockMultiThreadConnector {
    fn summary(&self) -> CloudAssistantConnectorSummary {
        CloudAssistantConnectorSummary {
            connector_id: self.connector_id.clone(),
            display_name: self.display_name.clone(),
            description: "Mock multi-conversation cloud connector".to_string(),
            description_locales: Default::default(),
            auth_kind: CloudAssistantAuthKind::ApiKey,
            capabilities: self.capabilities(),
            account_help_url: None,
            service_home_url: None,
            is_builtin: true,
            plugin_id: None,
            allowed_hosts: Vec::new(),
            oauth_connected: false,
            icon_data_uri: None,
            icon_light_data_uri: None,
            icon_dark_data_uri: None,
        }
    }

    fn capabilities(&self) -> CloudAssistantCapabilities {
        CloudAssistantCapabilities {
            list_conversations: true,
            create_conversation: true,
            ..Default::default()
        }
    }

    fn poll_profile(&self) -> CloudAssistantPollProfile {
        CloudAssistantPollProfile {
            turn_poll_ms: self.turn_poll_ms,
            idle_poll_ms: 0,
            long_turn_threshold_ms: 5_000,
        }
    }

    async fn verify_account(
        &self,
        _ctx: &CloudConnectorContext,
    ) -> Result<CloudRemoteAccountInfo, CloudConnectorError> {
        Ok(CloudRemoteAccountInfo {
            remote_account_id: format!("usr_{}", self.display_name.to_ascii_lowercase()),
            display_name: Some(self.display_name.clone()),
            email: Some("cloud@example.test".to_string()),
        })
    }

    async fn list_conversations(
        &self,
        _ctx: &CloudConnectorContext,
    ) -> Result<Vec<CloudRemoteConversation>, CloudConnectorError> {
        let mut st = self.state.lock().unwrap();
        st.list_calls += 1;
        let calls = st.list_calls;
        if let Some((ref target_id, threshold, ref next_title)) = st.delayed_title_update
            && calls >= threshold
        {
            let target_id = target_id.clone();
            let next_title = next_title.clone();
            if let Some(conv) = st
                .conversations
                .iter_mut()
                .find(|c| c.remote_conversation_id == target_id)
            {
                conv.title = next_title;
                conv.updated_at_ms = Some(conv.updated_at_ms.unwrap_or(1_760_000_000_000) + 5_000);
            }
            st.delayed_title_update = None;
        }
        Ok(st.conversations.clone())
    }

    async fn read_conversation(
        &self,
        _ctx: &CloudConnectorContext,
        remote_conversation_id: &str,
        _limit: usize,
    ) -> Result<CloudConversationRead, CloudConnectorError> {
        let delay_ms = self.state.lock().unwrap().read_delay_ms;
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
        let mut st = self.state.lock().unwrap();
        st.read_calls.push(remote_conversation_id.to_string());
        let messages = st
            .messages
            .get(remote_conversation_id)
            .cloned()
            .unwrap_or_default();
        let working = st
            .working
            .get(remote_conversation_id)
            .copied()
            .unwrap_or(false);
        let approvals = st
            .approvals
            .get(remote_conversation_id)
            .cloned()
            .unwrap_or_default();
        Ok(CloudConversationRead {
            title: None,
            messages,
            working: Some(working),
            approvals,
        })
    }

    async fn send_message(
        &self,
        _ctx: &CloudConnectorContext,
        remote_conversation_id: Option<&str>,
        payload: CloudOutboundMessage,
    ) -> Result<CloudSendReceipt, CloudConnectorError> {
        let rid = remote_conversation_id
            .unwrap_or(CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID)
            .to_string();
        Ok(CloudSendReceipt {
            remote_conversation_id: rid,
            remote_message_id: Some("rm_sent_1".to_string()),
            client_ref: payload.client_ref,
        })
    }
}

#[tokio::test]
async fn list_conversations_materializes_uncapped_sidebar_topics_lazily_without_duplicating_primary()
 {
    use vibex_db::BotSessionRepository;

    let (_dir, db_path, handle, events, _wakes) = setup_test_service(None);
    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-sidebar",
        "Muse",
        50,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![CloudRemoteConversation {
        remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
        title: "Main".to_string(),
        updated_at_ms: Some(base_ts),
    }]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-sidebar").unwrap(),
            api_key: Some("sk-muse-sidebar".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    let primary_sid = connected.bot.home_session_id.clone().unwrap();
    connector.wait_for_initial_sync().await;

    let mut remote_convs = vec![CloudRemoteConversation {
        remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
        title: "Main".to_string(),
        updated_at_ms: Some(base_ts),
    }];
    for idx in 1..=8 {
        remote_convs.push(CloudRemoteConversation {
            remote_conversation_id: format!("thread_{idx}"),
            title: format!("Research Thread {idx}"),
            updated_at_ms: Some(base_ts + (idx as i64) * 10_000),
        });
    }
    connector.set_conversations(remote_convs);
    connector.set_messages(
        "thread_5",
        vec![CloudNormalizedMessage {
            remote_message_id: "m_t5_1".to_string(),
            at_ms: Some(base_ts + 55_000),
            kind: CloudNormalizedMessageKind::Assistant {
                text: "Lazy imported reply for thread 5".to_string(),
                attachments: Vec::new(),
                streaming: false,
                proactive: false,
            },
        }],
        false,
    );

    // Clear events from connect, then run list_conversations explicitly.
    events.lock().unwrap().clear();
    let listed = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, BotEvent::BotUpdated { bot } if bot.id == connected.bot.id)),
        "materializing new remote conversations must emit BotEvent::BotUpdated"
    );
    assert_eq!(
        listed.len(),
        9,
        "sidebar topic catalog must not cap remote conversations at 6"
    );
    assert!(
        listed.iter().all(|c| c.session_id.is_some()),
        "every remote conversation must be materialized with a local mirror session"
    );

    // Sidebar query (`list_home_session_summaries_with_options`) returns primary + all 8 side topics.
    let summaries = {
        let conn = open_database(&db_path).unwrap();
        BotSessionRepository::list_home_session_summaries_with_options(
            &conn,
            &connected.bot.id,
            true,
        )
        .unwrap()
    };
    assert_eq!(summaries.len(), 9);
    let home_rows: Vec<_> = summaries.iter().filter(|s| s.is_home).collect();
    assert_eq!(
        home_rows.len(),
        1,
        "primary conversation must never be duplicated as a side topic"
    );
    assert_eq!(home_rows[0].session_id, primary_sid);

    // Lazy history import invariant: zero `read_conversation` calls for untouched side threads
    // during `list_conversations` and idle polling.
    {
        let conn = open_database(&db_path).unwrap();
        for idx in 1..=8 {
            let rec = CloudAssistantRepository::get_conversation(
                &conn,
                &connected.account.account_id,
                &format!("thread_{idx}"),
            )
            .unwrap()
            .expect("side thread materialized");
            assert!(
                !rec.initial_imported,
                "thread_{idx} must stay initial_imported=false until opened"
            );
        }
    }
    let _ = handle.poll_idle_tick_once().await.unwrap();
    let reads_before_open = connector.read_calls();
    assert!(
        reads_before_open
            .iter()
            .all(|rid| !rid.starts_with("thread_")),
        "untouched side threads must never be eagerly read during list or idle polling: {reads_before_open:?}"
    );

    // Clicking thread_5 in the sidebar opens it by `session_id`, lazily imports its history,
    // and keeps `bot.home_session_id` anchored to primary.
    let thread5_sid = listed
        .iter()
        .find(|c| c.remote_conversation_id == "thread_5")
        .and_then(|c| c.session_id.clone())
        .expect("thread_5 session_id");
    let opened = handle
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: None,
            session_id: Some(thread5_sid.clone()),
            title: None,
            preserve_archived: true,
        })
        .await
        .unwrap();
    assert_eq!(opened.session.id, thread5_sid);
    assert_eq!(opened.conversation.remote_conversation_id, "thread_5");

    let reads_after_open = connector.read_calls();
    assert_eq!(
        reads_after_open
            .iter()
            .filter(|rid| rid.as_str() == "thread_5")
            .count(),
        1
    );
    assert!(
        reads_after_open
            .iter()
            .all(|rid| rid == "main" || rid == "thread_5"),
        "only the opened side thread should have been lazily read: {reads_after_open:?}"
    );

    let conn = open_database(&db_path).unwrap();
    let t5_items = TimelineRepository::fetch_before(&conn, &thread5_sid, None, 20)
        .unwrap()
        .items;
    assert!(t5_items.iter().any(|item| matches!(
        &item.payload,
        TimelinePayload::AgentMessage(msg) if msg.text.contains("Lazy imported reply for thread 5")
    )));
    let t5_rec = CloudAssistantRepository::get_conversation(
        &conn,
        &connected.account.account_id,
        "thread_5",
    )
    .unwrap()
    .unwrap();
    assert!(t5_rec.initial_imported);
    let bot_after = BotRepository::get(&conn, &connected.bot.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        bot_after.home_session_id.as_ref(),
        Some(&primary_sid),
        "opening a side-chat must never overwrite bots.home_session_id"
    );
}

#[test]
fn cloud_conversation_title_placeholder_detection_and_update_resolution() {
    assert!(super::is_placeholder_cloud_conversation_title(
        "", "thread_1", "Muse", false
    ));
    assert!(super::is_placeholder_cloud_conversation_title(
        "thread_1", "thread_1", "Muse", false
    ));
    assert!(super::is_placeholder_cloud_conversation_title(
        "Muse (thread_1)",
        "thread_1",
        "Muse",
        false
    ));
    assert!(super::is_placeholder_cloud_conversation_title(
        "New Chat", "thread_1", "Muse", false
    ));
    assert!(super::is_placeholder_cloud_conversation_title(
        "新对话",
        "thread_1",
        "Muse",
        false
    ));
    assert!(super::is_placeholder_cloud_conversation_title(
        "Main", "main", "Muse", true
    ));
    assert!(!super::is_placeholder_cloud_conversation_title(
        "Q3 Roadmap",
        "thread_1",
        "Muse",
        false
    ));

    // Placeholder upgrades to meaningful remote title.
    assert_eq!(
        super::resolve_updated_cloud_conversation_title(
            "thread_1",
            "Q3 Roadmap",
            "thread_1",
            "Muse",
            false
        )
        .as_deref(),
        Some("Q3 Roadmap")
    );
    // Meaningful title updates when remote renames to another meaningful title.
    assert_eq!(
        super::resolve_updated_cloud_conversation_title(
            "Q3 Roadmap",
            "Q4 Execution Plan",
            "thread_1",
            "Muse",
            false
        )
        .as_deref(),
        Some("Q4 Execution Plan")
    );
    // Never overwrite a meaningful title with empty, raw remote ID, or placeholder.
    assert_eq!(
        super::resolve_updated_cloud_conversation_title(
            "Q3 Roadmap",
            "   ",
            "thread_1",
            "Muse",
            false
        ),
        None
    );
    assert_eq!(
        super::resolve_updated_cloud_conversation_title(
            "Q3 Roadmap",
            "thread_1",
            "thread_1",
            "Muse",
            false
        ),
        None
    );
    assert_eq!(
        super::resolve_updated_cloud_conversation_title(
            "Q3 Roadmap",
            "New Chat",
            "thread_1",
            "Muse",
            false
        ),
        None
    );
}

#[tokio::test]
async fn remote_title_updates_sync_to_db_emit_events_and_refresh_after_turn_settle() {
    let dir = TempDir::new().unwrap();
    let home_dir = dir.path().join("home");
    std::fs::create_dir_all(&home_dir).unwrap();
    let db_path = dir.path().join("cloud-title-sync.sqlite");
    {
        let mut conn = open_database(&db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
    }
    let manager = Arc::new(AgentManager::new(&db_path).unwrap());
    let handle = CloudAssistantHandle::new(home_dir, db_path.clone(), manager.clone());
    let events = Arc::new(Mutex::new(Vec::<BotEvent>::new()));
    let events_ref = Arc::clone(&events);
    handle.attach_callbacks(CloudAssistantCallbacks {
        emit_bot_event: Arc::new(move |ev| {
            events_ref.lock().unwrap().push(ev);
        }),
        wake_bot_info_only: Arc::new(|_, _, _| {}),
        deliver_room_handoff: Arc::new(|_, _, _| {}),
    });

    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-title",
        "Muse",
        25,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_title_1".to_string(),
            title: "New Chat".to_string(),
            updated_at_ms: Some(base_ts + 1_000),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_auto_1".to_string(),
            title: "thread_auto_1".to_string(),
            updated_at_ms: Some(base_ts + 2_000),
        },
    ]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-title").unwrap(),
            api_key: Some("sk-muse-title".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    connector.wait_for_initial_sync().await;

    // Initial materialization.
    let initial = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    let side_sid = initial
        .iter()
        .find(|c| c.remote_conversation_id == "thread_title_1")
        .and_then(|c| c.session_id.clone())
        .unwrap();
    let auto_sid = initial
        .iter()
        .find(|c| c.remote_conversation_id == "thread_auto_1")
        .and_then(|c| c.session_id.clone())
        .unwrap();

    // 1. Remote title rename persists to BOTH `cloud_assistant_conversations` & `agent_sessions`
    // and emits both `BotUpdated` and `SessionUpdated`.
    let mut session_rx = manager.subscribe_session_updates();
    events.lock().unwrap().clear();
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_title_1".to_string(),
            title: "Q3 Launch Checklist".to_string(),
            updated_at_ms: Some(base_ts + 10_000),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_auto_1".to_string(),
            title: "thread_auto_1".to_string(),
            updated_at_ms: Some(base_ts + 2_000),
        },
    ]);
    let listed = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    assert_eq!(
        listed
            .iter()
            .find(|c| c.remote_conversation_id == "thread_title_1")
            .map(|c| c.title.as_str()),
        Some("Q3 Launch Checklist")
    );
    {
        let conn = open_database(&db_path).unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_title_1",
        )
        .unwrap()
        .unwrap();
        let sess = SessionRepository::get(&conn, &side_sid).unwrap().unwrap();
        assert_eq!(conv.title, "Q3 Launch Checklist");
        assert_eq!(sess.title, "Q3 Launch Checklist");
    }
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, BotEvent::BotUpdated { bot } if bot.id == connected.bot.id)),
        "title sync must emit BotEvent::BotUpdated"
    );
    let mut saw_session_title_event = false;
    while let Ok(sess) = session_rx.try_recv() {
        if sess.id == side_sid && sess.title == "Q3 Launch Checklist" {
            saw_session_title_event = true;
            break;
        }
    }
    assert!(
        saw_session_title_event,
        "title sync must emit SessionUpdated via AgentManager"
    );

    // 2. Subsequent empty / raw-ID / placeholder titles must NEVER clobber a valid title.
    for bad_title in ["", "thread_title_1", "New Chat"] {
        connector.set_conversations(vec![
            CloudRemoteConversation {
                remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
                title: "Main".to_string(),
                updated_at_ms: Some(base_ts),
            },
            CloudRemoteConversation {
                remote_conversation_id: "thread_title_1".to_string(),
                title: bad_title.to_string(),
                updated_at_ms: Some(base_ts + 20_000),
            },
            CloudRemoteConversation {
                remote_conversation_id: "thread_auto_1".to_string(),
                title: "thread_auto_1".to_string(),
                updated_at_ms: Some(base_ts + 2_000),
            },
        ]);
        handle
            .list_conversations(&connected.account.account_id)
            .await
            .unwrap();
        let conn = open_database(&db_path).unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &side_sid)
                .unwrap()
                .unwrap()
                .title,
            "Q3 Launch Checklist",
            "bad remote title {bad_title:?} must not overwrite valid title"
        );
    }

    // 3. `open_conversation` syncs a fresher non-empty `request.title`.
    let opened = handle
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: Some("thread_title_1".to_string()),
            session_id: Some(side_sid.clone()),
            title: Some("Q3 Launch Finalized".to_string()),
            preserve_archived: false,
        })
        .await
        .unwrap();
    assert_eq!(opened.conversation.title, "Q3 Launch Finalized");
    assert_eq!(opened.session.title, "Q3 Launch Finalized");
    {
        let conn = open_database(&db_path).unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_title_1",
        )
        .unwrap()
        .unwrap();
        assert_eq!(conv.title, "Q3 Launch Finalized");
        assert_eq!(
            SessionRepository::get(&conn, &side_sid)
                .unwrap()
                .unwrap()
                .title,
            "Q3 Launch Finalized"
        );
    }

    // 4. Async remote title generation after a turn settles is picked up by the post-turn
    // refresh in `turn_follow_loop` and persisted to both tables.
    {
        let mut st = connector.state.lock().unwrap();
        let current_calls = st.list_calls;
        // First post-turn list call still returns placeholder; second follow-up call returns
        // the newly generated title (simulating async Muse thread title generation).
        st.delayed_title_update = Some((
            "thread_auto_1".to_string(),
            current_calls + 2,
            "Rust Async Debugging Notes".to_string(),
        ));
    }
    connector.set_messages(
        "thread_auto_1",
        vec![CloudNormalizedMessage {
            remote_message_id: "m_auto_reply_1".to_string(),
            at_ms: Some(base_ts + 30_000),
            kind: CloudNormalizedMessageKind::Assistant {
                text: "Here is your async debugging guide.".to_string(),
                attachments: Vec::new(),
                streaming: false,
                proactive: false,
            },
        }],
        false,
    );
    handle
        .send_direct_message(
            &connected.bot.id,
            Some(auto_sid.clone()),
            "Help me debug tokio tasks".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();

    let mut auto_title_synced = false;
    for _ in 0..80 {
        let conn = open_database(&db_path).unwrap();
        let sess_title = SessionRepository::get(&conn, &auto_sid)
            .unwrap()
            .unwrap()
            .title;
        let conv_title = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_auto_1",
        )
        .unwrap()
        .unwrap()
        .title;
        if sess_title == "Rust Async Debugging Notes" && conv_title == "Rust Async Debugging Notes"
        {
            auto_title_synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        auto_title_synced,
        "post-turn follow-up refresh must persist async auto-generated remote title"
    );
}

#[tokio::test]
async fn cloud_assistant_side_topic_archive_preserves_state_across_sync_and_protects_primary() {
    use crate::DesktopRuntimeFacade;

    let dir = TempDir::new().unwrap();
    let config = crate::DesktopRuntimeConfig::isolated_test(dir.path().join("home"));
    let db_path = config.database_path.clone();
    let runtime = crate::DesktopRuntime::start(config).await.unwrap();
    let bots = runtime.bots();
    let cloud = runtime.cloud_assistants();

    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-archive",
        "Muse",
        50,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_side_1".to_string(),
            title: "Side Planning".to_string(),
            updated_at_ms: Some(base_ts + 100_000),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_side_2".to_string(),
            title: "Design Review".to_string(),
            updated_at_ms: Some(base_ts + 200_000),
        },
    ]);
    connector.set_messages(
        "thread_side_1",
        vec![CloudNormalizedMessage {
            remote_message_id: "m_side1_hist".to_string(),
            at_ms: Some(base_ts + 105_000),
            kind: CloudNormalizedMessageKind::Assistant {
                text: "Archived side-chat history item".to_string(),
                attachments: Vec::new(),
                streaming: false,
                proactive: false,
            },
        }],
        false,
    );
    cloud.register_connector(connector.clone());

    let connected = cloud
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-archive").unwrap(),
            api_key: Some("sk-muse-archive".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    let primary_sid = connected.bot.home_session_id.clone().unwrap();
    connector.wait_for_initial_sync().await;

    let listed = cloud
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    let side1_sid = listed
        .iter()
        .find(|c| c.remote_conversation_id == "thread_side_1")
        .and_then(|c| c.session_id.clone())
        .unwrap();

    // 1. Primary topic is non-archivable; rename/delete on cloud mirror topics are guarded.
    let topics = bots.list_home_sessions(&connected.bot.id).unwrap();
    assert_eq!(topics.len(), 3);
    assert_eq!(
        bots.archive_direct_topic(&connected.bot.id, &primary_sid, true)
            .unwrap_err()
            .code,
        "bot_main_topic_protected"
    );
    assert_eq!(
        bots.rename_direct_topic(&connected.bot.id, &side1_sid, "Local Rename".to_string())
            .unwrap_err()
            .code,
        "cloud_assistant_topic_rename_unsupported"
    );
    assert_eq!(
        bots.delete_direct_topic(&connected.bot.id, &side1_sid)
            .await
            .unwrap_err()
            .code,
        "cloud_assistant_topic_delete_unsupported"
    );

    // 2. Archiving a non-home side topic syncs both `agent_sessions` and `cloud_assistant_conversations`
    // and blocks sending messages to it while archived.
    let archived_summary = bots
        .archive_direct_topic(&connected.bot.id, &side1_sid, true)
        .unwrap();
    assert!(archived_summary.archived_at_ms.is_some());
    {
        let conn = open_database(&db_path).unwrap();
        let sess = SessionRepository::get(&conn, &side1_sid).unwrap().unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_side_1",
        )
        .unwrap()
        .unwrap();
        assert!(sess.archived_at_ms.is_some());
        assert_eq!(sess.state, AgentSessionState::Archived);
        assert!(conv.archived);
    }
    let send_err = cloud
        .send_direct_message(
            &connected.bot.id,
            Some(side1_sid.clone()),
            "Should not send to archived".to_string(),
            Vec::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(send_err.code, "session_archived");

    // 3. Subsequent `list_conversations` sync MUST preserve local archived state without
    // unarchiving or creating a duplicate mirror session, even when remote reports newer activity.
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_side_1".to_string(),
            title: "Side Planning v2".to_string(),
            updated_at_ms: Some(base_ts + 999_000),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_side_2".to_string(),
            title: "Design Review".to_string(),
            updated_at_ms: Some(base_ts + 200_000),
        },
    ]);
    let active_after_archive = cloud
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    assert_eq!(
        active_after_archive.len(),
        2,
        "archived conversation must be excluded from active conversation list"
    );
    assert!(
        active_after_archive
            .iter()
            .all(|c| c.remote_conversation_id != "thread_side_1")
    );
    let topics_after_sync = bots.list_home_sessions(&connected.bot.id).unwrap();
    assert_eq!(
        topics_after_sync.len(),
        3,
        "sync must never create a duplicate mirror session for an archived conversation"
    );
    let archived_row = topics_after_sync
        .iter()
        .find(|t| t.session_id == side1_sid)
        .unwrap();
    assert!(archived_row.archived_at_ms.is_some());
    assert_eq!(archived_row.title, "Side Planning v2");

    // 4. Selecting an archived topic in the sidebar (`preserve_archived: true`) lazily imports
    // history without unarchiving it.
    let opened_archived = cloud
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: None,
            session_id: Some(side1_sid.clone()),
            title: None,
            preserve_archived: true,
        })
        .await
        .unwrap();
    assert!(opened_archived.session.archived_at_ms.is_some());
    assert_eq!(opened_archived.session.state, AgentSessionState::Archived);
    {
        let conn = open_database(&db_path).unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_side_1",
        )
        .unwrap()
        .unwrap();
        assert!(conv.archived);
        assert!(conv.initial_imported);
        let items = TimelineRepository::fetch_before(&conn, &side1_sid, None, 20)
            .unwrap()
            .items;
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::AgentMessage(msg) if msg.text.contains("Archived side-chat history item")
        )));
    }

    // 5. Unarchiving via `archive_direct_topic(..., false)` restores cleanly into active list.
    let restored_summary = bots
        .archive_direct_topic(&connected.bot.id, &side1_sid, false)
        .unwrap();
    assert!(restored_summary.archived_at_ms.is_none());
    {
        let conn = open_database(&db_path).unwrap();
        let sess = SessionRepository::get(&conn, &side1_sid).unwrap().unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_side_1",
        )
        .unwrap()
        .unwrap();
        assert!(sess.archived_at_ms.is_none());
        assert_eq!(sess.state, AgentSessionState::Idle);
        assert!(!conv.archived);
    }
    let active_after_restore = cloud
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    assert_eq!(active_after_restore.len(), 3);
    assert!(
        active_after_restore
            .iter()
            .any(|c| c.remote_conversation_id == "thread_side_1")
    );

    // 6. Re-archive, then explicitly reopen (`preserve_archived: false`) restores cleanly too.
    bots.archive_direct_topic(&connected.bot.id, &side1_sid, true)
        .unwrap();
    let reopened = cloud
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: Some("thread_side_1".to_string()),
            session_id: None,
            title: None,
            preserve_archived: false,
        })
        .await
        .unwrap();
    assert!(reopened.session.archived_at_ms.is_none());
    assert_eq!(reopened.session.state, AgentSessionState::Idle);
    {
        let conn = open_database(&db_path).unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_side_1",
        )
        .unwrap()
        .unwrap();
        assert!(!conv.archived);
    }

    let _ = runtime.shutdown().await;
}

#[tokio::test]
async fn concurrent_list_and_open_never_create_orphan_cloud_mirror_sessions() {
    use vibex_db::BotSessionRepository;

    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-race",
        "Muse",
        50,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![CloudRemoteConversation {
        remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
        title: "Main".to_string(),
        updated_at_ms: Some(base_ts),
    }]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-race").unwrap(),
            api_key: Some("sk-muse-race".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    connector.wait_for_initial_sync().await;

    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_race".to_string(),
            title: "Race Thread".to_string(),
            updated_at_ms: Some(base_ts + 10_000),
        },
    ]);

    let acc_id = connected.account.account_id.clone();
    let (list_res, open_res_1, open_res_2) = tokio::join!(
        handle.list_conversations(&acc_id),
        handle.open_conversation(CloudAssistantOpenConversationRequest {
            account_id: acc_id.clone(),
            remote_conversation_id: Some("thread_race".to_string()),
            session_id: None,
            title: Some("Race Thread".to_string()),
            preserve_archived: false,
        }),
        handle.open_conversation(CloudAssistantOpenConversationRequest {
            account_id: acc_id.clone(),
            remote_conversation_id: Some("thread_race".to_string()),
            session_id: None,
            title: Some("Race Thread".to_string()),
            preserve_archived: false,
        }),
    );

    let listed = list_res.unwrap();
    let opened_1 = open_res_1.unwrap();
    let opened_2 = open_res_2.unwrap();
    let listed_sid = listed
        .iter()
        .find(|c| c.remote_conversation_id == "thread_race")
        .and_then(|c| c.session_id.clone())
        .expect("thread_race materialized");

    assert_eq!(opened_1.session.id, listed_sid);
    assert_eq!(opened_2.session.id, listed_sid);

    let conn = open_database(&db_path).unwrap();
    let mirror_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM bot_sessions WHERE bot_id = ?1 AND kind = 'cloud_mirror'",
            rusqlite::params![connected.bot.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        mirror_count, 2,
        "concurrent list/open must never leave orphan cloud_mirror bot_sessions rows"
    );
    let summaries = BotSessionRepository::list_home_session_summaries_with_options(
        &conn,
        &connected.bot.id,
        true,
    )
    .unwrap();
    assert_eq!(summaries.len(), 2);
}

#[tokio::test]
async fn turn_poller_releases_before_delayed_title_refresh_and_skips_primary_retries() {
    let (_dir, _db_path, handle, _events, _wakes) = setup_test_service(None);
    // Use 400ms turn_poll_ms so delayed title refresh sleeps 400ms + 800ms, giving plenty of
    // deterministic headroom to observe poller release BEFORE the title refresh finishes.
    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-poller",
        "Muse",
        400,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_b2b".to_string(),
            title: "thread_b2b".to_string(),
            updated_at_ms: Some(base_ts + 1_000),
        },
    ]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-poller").unwrap(),
            api_key: Some("sk-muse-poller".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    connector.wait_for_initial_sync().await;
    let listed = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    let side_sid = listed
        .iter()
        .find(|c| c.remote_conversation_id == "thread_b2b")
        .and_then(|c| c.session_id.clone())
        .unwrap();
    let primary_sid = connected.bot.home_session_id.clone().unwrap();

    // 1. Side thread turn settles -> active_turn_pollers releases immediately while
    // delayed title refresh runs independently, so a back-to-back turn attaches a new poller.
    connector.set_messages(
        "thread_b2b",
        vec![CloudNormalizedMessage {
            remote_message_id: "m_b2b_1".to_string(),
            at_ms: Some(base_ts + 5_000),
            kind: CloudNormalizedMessageKind::Assistant {
                text: "First reply".to_string(),
                attachments: Vec::new(),
                streaming: false,
                proactive: false,
            },
        }],
        false,
    );
    handle
        .send_direct_message(
            &connected.bot.id,
            Some(side_sid.clone()),
            "First turn".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();

    // Wait until turn 1 settles and delayed title refresh has started.
    let mut poller_released_while_title_refresh_active = false;
    for _ in 0..80 {
        let poller_active =
            handle.is_turn_poller_active(&connected.account.account_id, "thread_b2b");
        let title_active =
            handle.is_title_refresh_active(&connected.account.account_id, "thread_b2b");
        if !poller_active && title_active {
            poller_released_while_title_refresh_active = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        poller_released_while_title_refresh_active,
        "active_turn_pollers must be released BEFORE delayed post-turn title refresh sleeps"
    );

    // Back-to-back turn 2 immediately spawns a fresh fast turn poller even while title refresh runs.
    connector.set_messages(
        "thread_b2b",
        vec![
            CloudNormalizedMessage {
                remote_message_id: "m_b2b_1".to_string(),
                at_ms: Some(base_ts + 5_000),
                kind: CloudNormalizedMessageKind::Assistant {
                    text: "First reply".to_string(),
                    attachments: Vec::new(),
                    streaming: false,
                    proactive: false,
                },
            },
            CloudNormalizedMessage {
                remote_message_id: "m_b2b_2".to_string(),
                at_ms: Some(base_ts + 6_000),
                kind: CloudNormalizedMessageKind::Assistant {
                    text: "Second reply".to_string(),
                    attachments: Vec::new(),
                    streaming: true,
                    proactive: false,
                },
            },
        ],
        true,
    );
    handle
        .send_direct_message(
            &connected.bot.id,
            Some(side_sid),
            "Second back-to-back turn".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();
    assert!(
        handle.is_turn_poller_active(&connected.account.account_id, "thread_b2b"),
        "back-to-back turn must immediately acquire a fast turn poller"
    );

    // 2. Primary conversation ("Main") must NEVER spawn delayed post-turn title-refresh retries.
    connector.set_messages(
        CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        vec![CloudNormalizedMessage {
            remote_message_id: "m_main_1".to_string(),
            at_ms: Some(base_ts + 7_000),
            kind: CloudNormalizedMessageKind::Assistant {
                text: "Primary reply".to_string(),
                attachments: Vec::new(),
                streaming: false,
                proactive: false,
            },
        }],
        false,
    );
    handle
        .send_direct_message(
            &connected.bot.id,
            Some(primary_sid),
            "Hello primary".to_string(),
            Vec::new(),
        )
        .await
        .unwrap();

    // Wait for primary turn poller to settle.
    for _ in 0..80 {
        if !handle.is_turn_poller_active(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !handle.is_title_refresh_active(
            &connected.account.account_id,
            CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID,
        ),
        "primary conversation must skip delayed placeholder title-refresh retries"
    );
}

#[tokio::test]
async fn title_backfill_preserves_historical_activity_timestamp_without_jumping_to_now() {
    use vibex_db::BotSessionRepository;

    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-order",
        "Muse",
        50,
    ));
    let now = unix_timestamp_ms();
    let old_ts = now - 72 * 60 * 60 * 1_000;
    let recent_ts = now - 60_000;
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(now - 30_000),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_old".to_string(),
            title: "thread_old".to_string(),
            updated_at_ms: Some(old_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_recent".to_string(),
            title: "Recent Active Work".to_string(),
            updated_at_ms: Some(recent_ts),
        },
    ]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-order").unwrap(),
            api_key: Some("sk-muse-order".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    connector.wait_for_initial_sync().await;
    let initial = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    let old_sid = initial
        .iter()
        .find(|c| c.remote_conversation_id == "thread_old")
        .and_then(|c| c.session_id.clone())
        .unwrap();
    let recent_sid = initial
        .iter()
        .find(|c| c.remote_conversation_id == "thread_recent")
        .and_then(|c| c.session_id.clone())
        .unwrap();

    // Backfill remote title on the 3-day-old thread WITHOUT advancing its activity timestamp.
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(now - 30_000),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_old".to_string(),
            title: "Three Days Ago Design".to_string(),
            updated_at_ms: Some(old_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_recent".to_string(),
            title: "Recent Active Work".to_string(),
            updated_at_ms: Some(recent_ts),
        },
    ]);
    handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();

    let conn = open_database(&db_path).unwrap();
    let old_sess = SessionRepository::get(&conn, &old_sid).unwrap().unwrap();
    assert_eq!(old_sess.title, "Three Days Ago Design");
    assert_eq!(
        old_sess.updated_at_ms, old_ts,
        "title backfill must not force updated_at_ms = now on older threads"
    );

    let summaries = BotSessionRepository::list_home_session_summaries_with_options(
        &conn,
        &connected.bot.id,
        true,
    )
    .unwrap();
    let side_order: Vec<VibexSessionId> = summaries
        .into_iter()
        .filter(|s| !s.is_home)
        .map(|s| s.session_id)
        .collect();
    assert_eq!(
        side_order,
        vec![recent_sid, old_sid],
        "recent thread must stay ordered ahead of title-backfilled 3-day-old thread"
    );
}

#[tokio::test]
async fn concurrent_sync_deduplicates_timeline_and_open_skips_fresh_or_archived_reads() {
    let (_dir, db_path, handle, _events, _wakes) = setup_test_service(None);
    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-sync-dedup",
        "Muse",
        50,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_sync".to_string(),
            title: "Sync Dedup Thread".to_string(),
            updated_at_ms: Some(base_ts + 5_000),
        },
    ]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-sync-dedup").unwrap(),
            api_key: Some("sk-muse-sync".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    connector.wait_for_initial_sync().await;
    let listed = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    let sync_sid = listed
        .iter()
        .find(|c| c.remote_conversation_id == "thread_sync")
        .and_then(|c| c.session_id.clone())
        .unwrap();

    // 1. Overlapping sync_conversation calls serialize per conversation -> zero duplicate bubbles.
    connector.state.lock().unwrap().read_delay_ms = 40;
    connector.set_messages(
        "thread_sync",
        vec![CloudNormalizedMessage {
            remote_message_id: "m_race_1".to_string(),
            at_ms: Some(base_ts + 10_000),
            kind: CloudNormalizedMessageKind::Assistant {
                text: "Unique assistant reply".to_string(),
                attachments: Vec::new(),
                streaming: false,
                proactive: false,
            },
        }],
        false,
    );
    let (r1, r2) = tokio::join!(
        handle.sync_conversation_once(&connected.account.account_id, "thread_sync", false),
        handle.sync_conversation_once(&connected.account.account_id, "thread_sync", false),
    );
    r1.unwrap();
    r2.unwrap();
    connector.state.lock().unwrap().read_delay_ms = 0;

    let items = {
        let conn = open_database(&db_path).unwrap();
        TimelineRepository::fetch_before(&conn, &sync_sid, None, 20)
            .unwrap()
            .items
    };
    let matching_replies = items
        .iter()
        .filter(|item| {
            matches!(
                &item.payload,
                TimelinePayload::AgentMessage(msg) if msg.text == "Unique assistant reply"
            )
        })
        .count();
    assert_eq!(
        matching_replies, 1,
        "serialized sync_conversation must append each remote message at most once"
    );

    // 2. Subsequent open_conversation while fresh skips redundant remote read.
    let reads_before_fresh_open = connector
        .read_calls()
        .iter()
        .filter(|id| id.as_str() == "thread_sync")
        .count();
    handle
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: None,
            session_id: Some(sync_sid.clone()),
            title: None,
            preserve_archived: true,
        })
        .await
        .unwrap();
    let reads_after_fresh_open = connector
        .read_calls()
        .iter()
        .filter(|id| id.as_str() == "thread_sync")
        .count();
    assert_eq!(
        reads_after_fresh_open, reads_before_fresh_open,
        "freshly polled already-imported conversation must skip redundant read on open"
    );

    // 3. Even when stale, viewing an already-imported archived topic read-only skips remote read.
    {
        let mut conn = open_database(&db_path).unwrap();
        SessionRepository::archive(&conn, &sync_sid).unwrap();
        CloudAssistantRepository::set_conversation_archived_by_session(&mut conn, &sync_sid, true)
            .unwrap();
        CloudAssistantRepository::update_conversation_sync_flags(
            &mut conn,
            &connected.account.account_id,
            "thread_sync",
            Some(true),
            Some(false),
            None,
            None,
            Some(unix_timestamp_ms() - 3_600_000),
        )
        .unwrap();
    }
    handle
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: None,
            session_id: Some(sync_sid),
            title: None,
            preserve_archived: true,
        })
        .await
        .unwrap();
    let reads_after_archived_open = connector
        .read_calls()
        .iter()
        .filter(|id| id.as_str() == "thread_sync")
        .count();
    assert_eq!(
        reads_after_archived_open, reads_after_fresh_open,
        "read-only open of already-imported archived conversation must skip remote read"
    );
}

#[tokio::test]
async fn archived_read_only_import_suppresses_side_effects_and_backfills_archive() {
    let (_dir, db_path, handle, events, _wakes) = setup_test_service(None);
    let connector = Arc::new(MockMultiThreadConnector::new(
        "builtin:muse-arch-ro",
        "Muse",
        50,
    ));
    let base_ts = 1_760_000_000_000i64;
    connector.set_conversations(vec![
        CloudRemoteConversation {
            remote_conversation_id: CLOUD_ASSISTANT_PRIMARY_CONVERSATION_ID.to_string(),
            title: "Main".to_string(),
            updated_at_ms: Some(base_ts),
        },
        CloudRemoteConversation {
            remote_conversation_id: "thread_arch_ro".to_string(),
            title: "Archived Read-Only Thread".to_string(),
            updated_at_ms: Some(base_ts + 5_000),
        },
    ]);
    handle.register_connector(connector.clone());

    let connected = handle
        .connect_account(CloudAssistantConnectRequest {
            connector_id: CloudAssistantConnectorId::parse("builtin:muse-arch-ro").unwrap(),
            api_key: Some("sk-muse-arch-ro".to_string()),
            display_name: Some("Muse".to_string()),
            accent_color: None,
            custom_silhouette: None,
        })
        .await
        .unwrap();
    connector.wait_for_initial_sync().await;
    let listed = handle
        .list_conversations(&connected.account.account_id)
        .await
        .unwrap();
    let arch_sid = listed
        .iter()
        .find(|c| c.remote_conversation_id == "thread_arch_ro")
        .and_then(|c| c.session_id.clone())
        .unwrap();

    // Simulate partial archive state: `cloud_assistant_conversations.archived = 1` while
    // `agent_sessions.archived_at_ms` is still NULL, and `initial_imported = 0`.
    {
        let mut conn = open_database(&db_path).unwrap();
        CloudAssistantRepository::set_conversation_archived_by_session(&mut conn, &arch_sid, true)
            .unwrap();
    }

    // Remote returns a proactive assistant message, a pending approval, AND `working: true`.
    {
        let mut st = connector.state.lock().unwrap();
        st.messages.insert(
            "thread_arch_ro".to_string(),
            vec![CloudNormalizedMessage {
                remote_message_id: "m_arch_proactive".to_string(),
                at_ms: Some(base_ts + 8_000),
                kind: CloudNormalizedMessageKind::Assistant {
                    text: "Archived proactive ping".to_string(),
                    attachments: Vec::new(),
                    streaming: false,
                    proactive: true,
                },
            }],
        );
        st.working.insert("thread_arch_ro".to_string(), true);
        st.approvals.insert(
            "thread_arch_ro".to_string(),
            vec![super::CloudPendingApproval {
                remote_ask_id: "ask_arch_1".to_string(),
                remote_ask_kind: "confirm".to_string(),
                title: "Confirm external action".to_string(),
                detail: "Should not trigger NeedsYou for archived thread".to_string(),
                options: vec![vibex_core::CloudAssistantApprovalOption {
                    id: "allow".to_string(),
                    label: Some("Allow".to_string()),
                    kind: vibex_core::CloudAssistantApprovalOptionKind::AllowOnce,
                }],
                external_url: None,
            }],
        );
    }

    events.lock().unwrap().clear();
    let opened = handle
        .open_conversation(CloudAssistantOpenConversationRequest {
            account_id: connected.account.account_id.clone(),
            remote_conversation_id: None,
            session_id: Some(arch_sid.clone()),
            title: None,
            preserve_archived: true,
        })
        .await
        .unwrap();

    // 1. `agent_sessions.archived_at_ms` & `state == Archived` were backfilled cleanly.
    assert!(
        opened.session.archived_at_ms.is_some(),
        "open_conversation(preserve_archived: true) must backfill agent_sessions.archived_at_ms"
    );
    assert_eq!(opened.session.state, AgentSessionState::Archived);

    // 2. History WAS lazily imported, while `asking_in_flight` remains false and no approvals persisted.
    {
        let conn = open_database(&db_path).unwrap();
        let conv = CloudAssistantRepository::get_conversation(
            &conn,
            &connected.account.account_id,
            "thread_arch_ro",
        )
        .unwrap()
        .unwrap();
        assert!(conv.archived);
        assert!(conv.initial_imported);
        assert!(
            !conv.asking_in_flight,
            "archived read-only sync must not flip asking_in_flight = true"
        );
        let items = TimelineRepository::fetch_before(&conn, &arch_sid, None, 20)
            .unwrap()
            .items;
        assert!(items.iter().any(|item| matches!(
            &item.payload,
            TimelinePayload::AgentMessage(msg) if msg.text == "Archived proactive ping"
        )));
        let pending_approvals = CloudAssistantRepository::list_pending_approval_tickets(
            &conn,
            Some(&connected.account.account_id),
        )
        .unwrap();
        assert!(
            pending_approvals.is_empty(),
            "archived read-only sync must not reconcile/insert pending approvals"
        );
    }

    // 3. Proactive notifications, approval updates, and NeedsYou updates were all suppressed.
    let recorded = events.lock().unwrap();
    assert!(
        !recorded
            .iter()
            .any(|ev| matches!(ev, BotEvent::CloudAssistantProactiveMessage { .. })),
        "archived read-only sync must suppress CloudAssistantProactiveMessage"
    );
    assert!(
        !recorded
            .iter()
            .any(|ev| matches!(ev, BotEvent::CloudAssistantApprovalUpdated { .. })),
        "archived read-only sync must suppress CloudAssistantApprovalUpdated"
    );
    assert!(
        !recorded
            .iter()
            .any(|ev| matches!(ev, BotEvent::NeedsYouUpdated { .. })),
        "archived read-only sync must suppress NeedsYouUpdated"
    );
}
