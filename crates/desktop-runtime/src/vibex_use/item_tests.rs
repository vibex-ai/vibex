use super::*;
use crate::{BotHandle, DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};
use serde_json::json;
use vibex_core::{
    AgentAuthContextStatus, AgentDelegationId, AgentId, AgentSessionSafety, BotRecord,
    CreateBotRequest, ErrorCategory, SessionRuntimeSelection, WorkspaceMode,
};
use vibex_db::AgentAuthContextRepository;

struct ItemFixture {
    _home: tempfile::TempDir,
    runtime: Arc<DesktopRuntime>,
    bots: BotHandle,
    service: Arc<VibexUseService>,
    db_path: PathBuf,
}

impl ItemFixture {
    async fn new() -> Self {
        let home = tempfile::tempdir().expect("create tempdir");
        let config = DesktopRuntimeConfig::isolated_test(home.path());
        let db_path = config.database_path.clone();
        // Pre-seed the default claude auth context as Authenticated before
        // starting the runtime so background auth bootstrap skips host probing
        // deterministically across machines without live CLI credentials.
        {
            let mut conn = open_database(&db_path).expect("open pre-start test db");
            vibex_db::apply_migrations(&mut conn).expect("apply migrations");
            let agent_id = AgentId::parse("claude").expect("parse claude agent id");
            let ctx = AgentAuthContextRepository::ensure_default(&conn, &agent_id)
                .expect("ensure default auth context");
            if ctx.status != AgentAuthContextStatus::Authenticated {
                AgentAuthContextRepository::compare_and_set(
                    &conn,
                    &ctx.id,
                    ctx.revision,
                    AgentAuthContextStatus::Authenticated,
                    Some("test@example.com"),
                    Some("test"),
                    Some(unix_timestamp_ms()),
                    true,
                )
                .expect("verify test auth context");
            }
        }
        let runtime = DesktopRuntime::start(config)
            .await
            .expect("start isolated runtime");
        let bots = runtime.bots();
        let service = runtime.vibex_use();
        Self {
            _home: home,
            runtime,
            bots,
            service,
            db_path,
        }
    }

    async fn shutdown(self) {
        let _ = self.runtime.shutdown().await;
    }

    fn open_db(&self) -> DbConnection {
        open_database(&self.db_path).expect("open test db")
    }

    fn actor_for(&self, session_id: VibexSessionId) -> VibexUseActor {
        VibexUseActor::new(self.service.authority().to_string(), session_id, 1)
    }

    async fn create_bot(&self, name: &str) -> (BotRecord, VibexSessionId, VibexUseActor) {
        let agent_id = AgentId::parse("claude").expect("parse claude agent id");
        let auth_ctx = {
            let conn = self.open_db();
            let ctx = AgentAuthContextRepository::ensure_default(&conn, &agent_id)
                .expect("ensure default auth context");
            if ctx.status == AgentAuthContextStatus::Authenticated {
                ctx
            } else {
                AgentAuthContextRepository::compare_and_set(
                    &conn,
                    &ctx.id,
                    ctx.revision,
                    AgentAuthContextStatus::Authenticated,
                    Some("test@example.com"),
                    Some("test"),
                    Some(unix_timestamp_ms()),
                    true,
                )
                .expect("verify test auth context")
            }
        };
        let bot = self
            .bots
            .create_bot(CreateBotRequest {
                name: name.to_string(),
                description: Some(format!("{name} assistant")),
                template_id: None,
                soul: Some(format!("# {name}\n")),
                avatar: None,
                reply_style: None,
                default_runtime: Some(SessionRuntimeSelection::agent_default(
                    agent_id,
                    auth_ctx.id,
                )),
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: Vec::new(),
                skill_project_ids: Vec::new(),
                memory_config: None,
                look_around: None,
            })
            .await
            .expect("create bot");
        let home_sid = bot.home_session_id.clone().expect("bot home session");
        let actor = self.actor_for(home_sid.clone());
        (bot, home_sid, actor)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_item_upsert_expected_status_cas_and_concurrent_claim() {
    let fx = ItemFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("CasBot").await;
    let side_topic = fx
        .bots
        .create_direct_topic(&bot.id, Some("Side Topic".to_string()))
        .await
        .expect("create side topic");
    let side_actor = fx.actor_for(side_topic.id.clone());

    // Creating a new item with expectedStatus is rejected cleanly.
    let create_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotItemUpsert,
            json!({
                "title": "Should fail",
                "status": "planned",
                "expectedStatus": "planned"
            }),
        )
        .await
        .expect_err("expectedStatus without itemId must fail");
    assert_eq!(create_err.code, use_codes::REQUEST_INVALID);

    // Create item #1 in planned status from home_sid.
    let created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotItemUpsert,
            json!({
                "title": "Fix CAS race",
                "summary": "Queued",
                "status": "planned"
            }),
        )
        .await
        .expect("create planned item");
    let item_id = created["id"].as_str().expect("item id").to_string();
    assert_eq!(created["originSessionId"], home_sid.as_str());

    // Concurrent CAS claims expecting planned -> working across threads: exactly one wins.
    let del_a = AgentDelegationId::new().as_str().to_string();
    let del_b = AgentDelegationId::new().as_str().to_string();
    let service_a = Arc::clone(&fx.service);
    let actor_a = actor.clone();
    let item_id_a = item_id.clone();
    let claim_a = tokio::spawn(async move {
        service_a
            .call(
                actor_a,
                VibexUseTool::BotItemUpsert,
                json!({
                    "itemId": item_id_a,
                    "title": "Fix CAS race",
                    "summary": "Claimed by A",
                    "status": "working",
                    "expectedStatus": "planned",
                    "delegationId": del_a
                }),
            )
            .await
    });
    let service_b = Arc::clone(&fx.service);
    let actor_b = side_actor.clone();
    let item_id_b = item_id.clone();
    let claim_b = tokio::spawn(async move {
        service_b
            .call(
                actor_b,
                VibexUseTool::BotItemUpsert,
                json!({
                    "itemId": item_id_b,
                    "title": "Fix CAS race",
                    "summary": "Claimed by B",
                    "status": "working",
                    "expectedStatus": "planned",
                    "delegationId": del_b
                }),
            )
            .await
    });
    let (res_a, res_b) = tokio::join!(claim_a, claim_b);
    let (winner, conflict_err) = match (res_a.expect("join a"), res_b.expect("join b")) {
        (Ok(ok), Err(err)) | (Err(err), Ok(ok)) => (ok, err),
        (Ok(_), Ok(_)) => panic!("both concurrent CAS claims succeeded"),
        (Err(e1), Err(e2)) => panic!("both concurrent CAS claims failed: {e1} / {e2}"),
    };
    let winner_delegation = winner["linkedDelegationIds"][0]
        .as_str()
        .expect("winner delegation id");
    assert_eq!(winner["status"], "working");
    // Updating from another session must preserve the item's original originSessionId.
    assert_eq!(winner["originSessionId"], home_sid.as_str());

    assert_eq!(conflict_err.category, ErrorCategory::Conflict);
    assert_eq!(conflict_err.code, "bot_item_conflict");
    assert!(conflict_err.message.contains("working"));
    assert!(conflict_err.message.contains(winner_delegation));
    assert!(
        conflict_err
            .diagnostics
            .iter()
            .any(|d| d.key == "status" && d.value == "working")
    );
    assert!(
        conflict_err
            .diagnostics
            .iter()
            .any(|d| d.key == "linkedDelegationIds" && d.value.contains(winner_delegation))
    );

    // Updating without expectedStatus from a different session remains backward compatible
    // and keeps the original originSessionId intact.
    let updated = fx
        .service
        .call(
            side_actor,
            VibexUseTool::BotItemUpsert,
            json!({
                "itemId": item_id,
                "title": "Fix CAS race",
                "summary": "Completed",
                "status": "done"
            }),
        )
        .await
        .expect("unconditional update must succeed");
    assert_eq!(updated["status"], "done");
    assert_eq!(updated["originSessionId"], home_sid.as_str());

    fx.shutdown().await;
}

#[tokio::test]
async fn bot_item_list_and_get_filter_isolate_and_return_full_details() {
    let fx = ItemFixture::new().await;
    let (bot_a, home_a, actor_a) = fx.create_bot("AlphaBot").await;
    let (_bot_b, _home_b, actor_b) = fx.create_bot("BetaBot").await;

    let del_id = AgentDelegationId::new().as_str().to_string();
    let a1 = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemUpsert,
            json!({
                "title": "Alpha planned",
                "status": "planned"
            }),
        )
        .await
        .expect("create a1");
    let a2 = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemUpsert,
            json!({
                "title": "Alpha working",
                "summary": "In progress",
                "status": "working",
                "delegationId": del_id,
                "prRepo": "vibex-ai/vibex",
                "prNumber": 128,
                "prUrl": "https://github.com/vibex-ai/vibex/pull/128"
            }),
        )
        .await
        .expect("create a2");
    let _a3 = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemUpsert,
            json!({
                "title": "Alpha done",
                "status": "done"
            }),
        )
        .await
        .expect("create a3");
    let b1 = fx
        .service
        .call(
            actor_b.clone(),
            VibexUseTool::BotItemUpsert,
            json!({
                "title": "Beta planned",
                "status": "planned"
            }),
        )
        .await
        .expect("create b1");

    // List all items for AlphaBot: sees only AlphaBot's 3 items.
    let listed_all = fx
        .service
        .call(actor_a.clone(), VibexUseTool::BotItemList, json!({}))
        .await
        .expect("list all alpha items");
    assert_eq!(listed_all["botId"], bot_a.id.as_str());
    assert_eq!(listed_all["count"], 3);
    assert!(
        listed_all["items"]
            .as_array()
            .expect("items array")
            .iter()
            .all(|item| item["botId"] == bot_a.id.as_str())
    );

    // Filter by status=planned.
    let listed_planned = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemList,
            json!({ "status": "planned" }),
        )
        .await
        .expect("list planned alpha items");
    assert_eq!(listed_planned["count"], 1);
    assert_eq!(listed_planned["items"][0]["id"], a1["id"]);

    // Limit caps results.
    let listed_limited = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemList,
            json!({ "limit": 2 }),
        )
        .await
        .expect("list limited alpha items");
    assert_eq!(listed_limited["count"], 2);

    // Invalid limit=0 rejected.
    let bad_limit = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemList,
            json!({ "limit": 0 }),
        )
        .await
        .expect_err("limit 0 must fail");
    assert_eq!(bad_limit.code, use_codes::REQUEST_INVALID);

    // Get by itemId returns full details including linkedDelegationIds, linkedPrRefs, originSessionId.
    let fetched_by_id = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemGet,
            json!({ "itemId": a2["id"] }),
        )
        .await
        .expect("get a2 by id");
    assert_eq!(fetched_by_id["status"], "working");
    assert_eq!(fetched_by_id["number"], 2);
    assert_eq!(fetched_by_id["linkedDelegationIds"], json!([del_id]));
    assert_eq!(fetched_by_id["linkedPrRefs"][0]["repo"], "vibex-ai/vibex");
    assert_eq!(fetched_by_id["linkedPrRefs"][0]["number"], 128);
    assert_eq!(fetched_by_id["originSessionId"], home_a.as_str());

    // Get by sequential number works and is bot-scoped.
    let fetched_by_num = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemGet,
            json!({ "number": 2 }),
        )
        .await
        .expect("get a2 by number");
    assert_eq!(fetched_by_num["id"], a2["id"]);

    // BetaBot cannot read AlphaBot's item by itemId.
    let cross_bot_err = fx
        .service
        .call(
            actor_b.clone(),
            VibexUseTool::BotItemGet,
            json!({ "itemId": a2["id"] }),
        )
        .await
        .expect_err("cross-bot itemId get must fail");
    assert_eq!(cross_bot_err.code, "bot_item_forbidden");

    // BetaBot's number #1 resolves to BetaBot's own item, not AlphaBot's.
    let beta_num1 = fx
        .service
        .call(
            actor_b.clone(),
            VibexUseTool::BotItemGet,
            json!({ "number": 1 }),
        )
        .await
        .expect("get b1 by number");
    assert_eq!(beta_num1["id"], b1["id"]);

    // Missing both itemId and number fails cleanly.
    let missing_ref = fx
        .service
        .call(actor_a.clone(), VibexUseTool::BotItemGet, json!({}))
        .await
        .expect_err("missing itemId and number must fail");
    assert_eq!(missing_ref.code, use_codes::REQUEST_INVALID);

    // Mismatched itemId and number fails cleanly.
    let mismatch_err = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotItemGet,
            json!({ "itemId": a2["id"], "number": 1 }),
        )
        .await
        .expect_err("mismatched itemId and number must fail");
    assert_eq!(mismatch_err.code, use_codes::REQUEST_INVALID);

    fx.shutdown().await;
}

#[tokio::test]
async fn bot_item_read_tools_reject_non_bot_sessions() {
    let fx = ItemFixture::new().await;
    let plain_sid = {
        let conn = fx.open_db();
        let (_project, workspace) = vibex_db::WorkspaceRepository::ensure(
            &conn,
            "~/tmp/vibex-item-plain-session-test",
            WorkspaceMode::CurrentCheckout,
        )
        .expect("ensure workspace");
        let now = unix_timestamp_ms();
        let session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "Plain session".to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("codex").expect("parse codex"),
            state: vibex_core::AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).expect("insert plain session");
        session.id
    };
    let plain_actor = fx.actor_for(plain_sid);

    for (tool, args) in [
        (VibexUseTool::BotItemList, json!({})),
        (VibexUseTool::BotItemGet, json!({ "number": 1 })),
    ] {
        let err = fx
            .service
            .call(plain_actor.clone(), tool, args)
            .await
            .expect_err("non-Bot session must not access Bot item tools");
        assert_eq!(err.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);
    }

    fx.shutdown().await;
}

#[tokio::test]
async fn open_skips_migrations_when_database_is_current_and_applies_when_behind() {
    let fx = ItemFixture::new().await;
    let legacy_id = vibex_core::ProviderProfileId::parse("provider_open_guard_probe")
        .expect("parse synthetic provider profile id");
    {
        let conn = fx.open_db();
        assert!(vibex_db::database_is_current(&conn).expect("check current"));
        let mut profile =
            vibex_core::ProviderProfile::local_default(vibex_core::ProviderKind::Claude);
        profile.id = legacy_id.clone();
        profile.display_name = "Guard Probe".to_string();
        profile.status = vibex_core::ProviderProfileStatus::Enabled;
        profile.base_url = Some("https://example.invalid/v1".to_string());
        profile.default_model = Some("claude-sonnet-4-5".to_string());
        vibex_db::ProviderProfileRepository::insert(&conn, &profile)
            .expect("insert synthetic legacy profile");
    }

    // Current schema: `open()` must skip `apply_migrations()` (and its legacy backfill).
    let conn = fx.service.open().expect("open current db");
    let binding_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM agent_model_provider_bindings_v2 WHERE legacy_provider_profile_id = ?1",
            rusqlite::params![legacy_id.as_str()],
            |row| row.get(0),
        )
        .expect("count backfilled bindings");
    assert_eq!(
        binding_count, 0,
        "VibexUseService::open() must not rerun migrations when database_is_current() is true"
    );

    // Outdated schema: `open()` must detect `!database_is_current()` and apply migrations.
    conn.execute(
        "DELETE FROM schema_migrations WHERE version = ?1",
        rusqlite::params![vibex_db::CURRENT_SCHEMA_VERSION],
    )
    .expect("rewind latest schema version");
    assert!(!vibex_db::database_is_current(&conn).expect("check outdated"));
    drop(conn);

    let conn = fx.service.open().expect("open outdated db");
    assert!(
        vibex_db::database_is_current(&conn).expect("check restored current"),
        "VibexUseService::open() must run migrations when database_is_current() is false"
    );
    let binding_count_after: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM agent_model_provider_bindings_v2 WHERE legacy_provider_profile_id = ?1",
            rusqlite::params![legacy_id.as_str()],
            |row| row.get(0),
        )
        .expect("count backfilled bindings after migration");
    assert_eq!(
        binding_count_after, 1,
        "VibexUseService::open() should apply migrations and backfill when behind"
    );
    drop(conn);

    fx.shutdown().await;
}
