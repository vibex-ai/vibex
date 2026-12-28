//! Deterministic mock-server & domain tests for CloudAssistantService and ManusConnector.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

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
    CloudAssistantResolveHandoffConsentRequest, TimelinePayload, VibexSessionId, WorkspaceMode,
    decode_cloud_message_origin, unix_timestamp_ms,
};
use vibex_db::{
    BotRepository, CloudAssistantRepository, SessionRepository, TimelineRepository,
    WorkspaceRepository, apply_migrations, open_database,
};

use super::manus::ManusConnector;
use super::{
    CloudAssistantCallbacks, CloudAssistantConnector, CloudAssistantHandle, CloudConnectorContext,
    CloudConnectorError, CloudConversationRead, CloudOutboundMessage, CloudRemoteAccountInfo,
    CloudRemoteConversation, CloudSendReceipt,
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

fn setup_test_service(
    mock_url: Option<&str>,
) -> (
    TempDir,
    std::path::PathBuf,
    CloudAssistantHandle,
    TestEventLog,
    TestWakeLog,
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
    let events_ref = Arc::clone(&events);
    let wakes_ref = Arc::clone(&wakes);
    handle.attach_callbacks(CloudAssistantCallbacks {
        emit_bot_event: Arc::new(move |ev| {
            events_ref.lock().unwrap().push(ev);
        }),
        wake_bot_info_only: Arc::new(move |bot_id, sid, prompt| {
            wakes_ref.lock().unwrap().push((bot_id, sid, prompt));
        }),
    });
    (dir, db_path, handle, events, wakes)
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
            title: Some("Research Desk".to_string()),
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
                auth_kind: CloudAssistantAuthKind::ApiKey,
                capabilities: self.capabilities(),
                account_help_url: None,
                service_home_url: None,
                is_builtin: true,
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
