use super::*;
use crate::{BotHandle, DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade};
use serde_json::json;
use vibex_core::{
    AgentAuthContextStatus, AgentId, AgentSessionSafety, BotEvent, BotLookAroundConfig, BotRecord,
    CreateBotRequest, ProviderKind, ScheduledTaskBotRoutineMode, ScheduledTaskCreateRequest,
    ScheduledTaskId, ScheduledTaskIntervalSchedule, ScheduledTaskRunCreateRequest,
    ScheduledTaskRunStatus, ScheduledTaskRunTrigger, ScheduledTaskSchedule, ScheduledTaskStatus,
    ScheduledTaskTarget, SessionRuntimeSelection, UpdateBotRequest, UserMessagePayload,
    VibexOperationId, VibexUseRef, WorkspaceMode,
};
use vibex_db::{AgentAuthContextRepository, ScheduledTaskRepository};

struct RoutineFixture {
    _home: tempfile::TempDir,
    runtime: Arc<DesktopRuntime>,
    bots: BotHandle,
    service: Arc<VibexUseService>,
    db_path: PathBuf,
}

impl RoutineFixture {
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

    fn set_turn_provenance(&self, session_id: &VibexSessionId, provenance: MessageProvenance) {
        let mut conn = self.open_db();
        TimelineRepository::append(
            &mut conn,
            session_id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                mentions: Vec::new(),
                text: "routine management turn".to_string(),
                attachments: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .expect("append user turn");
    }

    fn set_owner_turn(&self, session_id: &VibexSessionId) {
        self.set_turn_provenance(session_id, MessageProvenance::HumanInput);
    }

    fn set_owner_routine_turn(&self, session_id: &VibexSessionId) {
        self.set_turn_provenance(
            session_id,
            MessageProvenance::SystemContinuation {
                policy_id: "scheduled_task".to_string(),
                trigger_event_id: "evt_routine_test".to_string(),
            },
        );
    }

    fn set_info_only_turn(&self, session_id: &VibexSessionId) {
        self.set_turn_provenance(
            session_id,
            MessageProvenance::DelegatedInput {
                actor_session_ref: VibexUseRef::session(&VibexSessionId::new()),
                task_ref: None,
                operation_ref: VibexUseRef::operation(&VibexOperationId::new()),
                actor_bot_id: None,
                actor_bot_name: None,
            },
        );
    }

    fn enable_look_around(&self, bot_id: &vibex_core::BotId) -> ScheduledTaskId {
        self.bots
            .update_bot(UpdateBotRequest {
                bot_id: bot_id.clone(),
                name: None,
                description: None,
                avatar: None,
                reply_style: None,
                soul: None,
                default_runtime: None,
                autonomy_preset: None,
                execution_policy: None,
                allowed_project_ids: None,
                skill_project_ids: None,
                memory_config: None,
                look_around: Some(BotLookAroundConfig {
                    enabled: true,
                    interval_minutes: 60,
                    weekdays_only: false,
                    consecutive_failures: 0,
                }),
            })
            .expect("enable look_around");
        self.bots
            .list_bot_routines(bot_id)
            .expect("list routines")
            .into_iter()
            .find(|task| {
                matches!(
                    task.target,
                    ScheduledTaskTarget::BotRoutine {
                        mode: ScheduledTaskBotRoutineMode::LookAround,
                        ..
                    }
                )
            })
            .expect("look_around routine should exist")
            .id
    }

    fn drain_bot_updated_ids(rx: &mut tokio::sync::broadcast::Receiver<BotEvent>) -> Vec<String> {
        let mut ids = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let BotEvent::BotUpdated { bot } = event {
                ids.push(bot.id.as_str().to_string());
            }
        }
        ids
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_list_update_delete_happy_path_and_events() {
    let fx = RoutineFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("Routine Alpha").await;
    fx.set_owner_turn(&home_sid);

    let look_around_id = fx.enable_look_around(&bot.id);

    let created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Morning standup digest",
                "prompt": "Summarize yesterday's merged PRs",
                "scheduleKind": "daily",
                "hour": 9,
                "minute": 30,
                "timezone": "UTC",
            }),
        )
        .await
        .expect("create routine");
    let task_id_str = created["taskId"]
        .as_str()
        .expect("taskId string")
        .to_string();
    let task_id = ScheduledTaskId::parse(&task_id_str).expect("parse taskId");

    // Seed a completed run so lastRunAtMs is deterministically populated.
    let expected_last_run_ms = 1_700_000_123_000_i64;
    {
        let conn = fx.open_db();
        ScheduledTaskRepository::create_run(
            &conn,
            ScheduledTaskRunCreateRequest {
                task_id: task_id.clone(),
                status: ScheduledTaskRunStatus::Succeeded,
                trigger: ScheduledTaskRunTrigger::Scheduler,
                session_id: None,
                due_at_ms: expected_last_run_ms - 5_000,
                started_at_ms: Some(expected_last_run_ms - 4_000),
                ended_at_ms: Some(expected_last_run_ms),
                attempt: 1,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
            },
        )
        .expect("seed scheduled task run");
    }

    // 1. List routines: returns custom routine + built-in look_around with full structured fields.
    let listed = fx
        .service
        .call(actor.clone(), VibexUseTool::BotRoutineList, json!({}))
        .await
        .expect("list routines");
    assert_eq!(listed["botId"], json!(bot.id.as_str()));
    assert_eq!(listed["count"], json!(2));
    let routines = listed["routines"].as_array().expect("routines array");

    let custom_entry = routines
        .iter()
        .find(|entry| entry["taskId"] == json!(task_id_str))
        .expect("custom routine entry");
    assert_eq!(custom_entry["title"], json!("Morning standup digest"));
    assert_eq!(custom_entry["status"], json!("active"));
    assert_eq!(custom_entry["paused"], json!(false));
    assert_eq!(custom_entry["schedule"], json!("Daily at 09:30"));
    assert!(custom_entry["nextRunAtMs"].as_i64().is_some());
    assert_eq!(custom_entry["lastRunAtMs"], json!(expected_last_run_ms));
    assert_eq!(
        custom_entry["prompt"],
        json!("Summarize yesterday's merged PRs")
    );
    assert_eq!(custom_entry["mode"], json!("home_session"));
    assert_eq!(custom_entry["isSystem"], json!(false));
    assert!(custom_entry["systemKind"].is_null());

    let system_entry = routines
        .iter()
        .find(|entry| entry["taskId"] == json!(look_around_id.as_str()))
        .expect("look_around routine entry");
    assert_eq!(system_entry["mode"], json!("look_around"));
    assert_eq!(system_entry["isSystem"], json!(true));
    assert_eq!(system_entry["systemKind"], json!("look_around"));
    assert!(system_entry["lastRunAtMs"].is_null());

    // Subscribe to BotEvent::BotUpdated to verify immediate UI/runtime refresh notifications.
    let mut events = fx.bots.subscribe_events();

    // 2. Pause the custom routine.
    let paused = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id_str,
                "paused": true,
            }),
        )
        .await
        .expect("pause routine");
    assert_eq!(paused["status"], json!("paused"));
    assert_eq!(paused["paused"], json!(true));
    assert!(
        RoutineFixture::drain_bot_updated_ids(&mut events)
            .iter()
            .any(|id| id == bot.id.as_str()),
        "pausing a routine must emit BotEvent::BotUpdated"
    );

    // 3. Resume + update title, prompt, and interval schedule in one call.
    let updated_interval = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id_str,
                "paused": false,
                "title": "CI health check",
                "prompt": "Check latest CI workflows and alert on regressions",
                "scheduleKind": "interval",
                "intervalMinutes": 30,
            }),
        )
        .await
        .expect("resume and edit routine");
    assert_eq!(updated_interval["status"], json!("active"));
    assert_eq!(updated_interval["paused"], json!(false));
    assert_eq!(updated_interval["title"], json!("CI health check"));
    assert_eq!(
        updated_interval["prompt"],
        json!("Check latest CI workflows and alert on regressions")
    );
    assert_eq!(updated_interval["schedule"], json!("Every 30 min"));
    assert!(updated_interval["nextRunAtMs"].as_i64().is_some());
    assert!(
        RoutineFixture::drain_bot_updated_ids(&mut events)
            .iter()
            .any(|id| id == bot.id.as_str()),
        "updating a routine must emit BotEvent::BotUpdated"
    );

    // 4. Switch to daily with custom timezone, then adjust only `hour` to verify preservation.
    let updated_daily = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id_str,
                "scheduleKind": "daily",
                "hour": 14,
                "minute": 15,
                "timezone": "Asia/Shanghai",
            }),
        )
        .await
        .expect("update to daily schedule");
    assert_eq!(updated_daily["schedule"], json!("Daily at 14:15"));
    assert_eq!(
        updated_daily["scheduleSpec"]["data"]["timezone"],
        json!("Asia/Shanghai")
    );

    let updated_hour_only = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id_str,
                "hour": 16,
            }),
        )
        .await
        .expect("update daily hour only");
    assert_eq!(updated_hour_only["schedule"], json!("Daily at 16:15"));
    assert_eq!(
        updated_hour_only["scheduleSpec"]["data"]["timezone"],
        json!("Asia/Shanghai")
    );

    // 5. Switch to one-shot schedule.
    let updated_once = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id_str,
                "scheduleKind": "once",
                "delayMinutes": 45,
            }),
        )
        .await
        .expect("update to one-shot schedule");
    assert_eq!(updated_once["schedule"], json!("One-shot"));
    assert!(updated_once["nextRunAtMs"].as_i64().is_some());
    RoutineFixture::drain_bot_updated_ids(&mut events);

    // 6. Soft-delete the routine and confirm event refresh + disappearance from list.
    let deleted = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": task_id_str }),
        )
        .await
        .expect("delete routine");
    assert_eq!(deleted["taskId"], json!(task_id_str));
    assert_eq!(deleted["status"], json!("deleted"));
    assert_eq!(deleted["deleted"], json!(true));
    assert!(deleted["deletedAtMs"].as_i64().is_some());
    assert!(
        RoutineFixture::drain_bot_updated_ids(&mut events)
            .iter()
            .any(|id| id == bot.id.as_str()),
        "deleting a routine must emit BotEvent::BotUpdated"
    );

    let after_delete = fx
        .service
        .call(actor.clone(), VibexUseTool::BotRoutineList, json!({}))
        .await
        .expect("list routines after delete");
    assert_eq!(after_delete["count"], json!(1));
    assert_eq!(
        after_delete["routines"][0]["taskId"],
        json!(look_around_id.as_str())
    );

    // Re-updating or re-deleting the soft-deleted routine is rejected as not found.
    let update_deleted_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_id_str, "paused": true }),
        )
        .await
        .expect_err("updating deleted routine must fail");
    assert_eq!(
        update_deleted_err.code,
        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED
    );

    let delete_again_err = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": task_id_str }),
        )
        .await
        .expect_err("deleting routine twice must fail");
    assert_eq!(
        delete_again_err.code,
        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED
    );
    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_info_only_fence_allows_self_list_and_blocks_mutations() {
    let fx = RoutineFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("Guarded Bot").await;
    fx.set_owner_turn(&home_sid);

    let created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Nightly audit",
                "prompt": "Audit open items",
                "scheduleKind": "daily",
            }),
        )
        .await
        .expect("create routine on owner turn");
    let task_id_str = created["taskId"].as_str().unwrap().to_string();
    let task_id = ScheduledTaskId::parse(&task_id_str).unwrap();

    // Flip turn authority to info_only.
    fx.set_info_only_turn(&home_sid);

    // Read-only self list succeeds (both implicit and explicit self targetBot).
    let listed = fx
        .service
        .call(actor.clone(), VibexUseTool::BotRoutineList, json!({}))
        .await
        .expect("info_only turn may list own routines");
    assert_eq!(listed["count"], json!(1));

    let listed_self = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineList,
            json!({ "targetBot": bot.slug }),
        )
        .await
        .expect("info_only turn may list own routines via self targetBot");
    assert_eq!(listed_self["count"], json!(1));

    // Write tools are strictly denied.
    let update_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id_str,
                "paused": true,
            }),
        )
        .await
        .expect_err("info_only turn must not update routines");
    assert_eq!(update_err.code, "bot_authority_denied");

    let delete_err = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": task_id_str }),
        )
        .await
        .expect_err("info_only turn must not delete routines");
    assert_eq!(delete_err.code, "bot_authority_denied");

    // Verify DB row remained untouched.
    let stored = ScheduledTaskRepository::get(&fx.open_db(), &task_id)
        .expect("load task")
        .expect("task still exists");
    assert_eq!(stored.status, ScheduledTaskStatus::Active);
    assert_eq!(stored.title, "Nightly audit");
    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_cross_bot_requires_owner_and_verifies_bot_ownership() {
    let fx = RoutineFixture::new().await;
    let (bot_a, home_a, actor_a) = fx.create_bot("Bot Alpha").await;
    let (bot_b, home_b, actor_b) = fx.create_bot("Bot Beta").await;

    fx.set_owner_turn(&home_a);
    fx.set_owner_turn(&home_b);

    let task_a = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Alpha Routine",
                "prompt": "Check alpha",
                "scheduleKind": "daily",
            }),
        )
        .await
        .expect("create alpha routine")["taskId"]
        .as_str()
        .unwrap()
        .to_string();

    let task_b = fx
        .service
        .call(
            actor_b.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Beta Routine",
                "prompt": "Check beta",
                "scheduleKind": "daily",
            }),
        )
        .await
        .expect("create beta routine")["taskId"]
        .as_str()
        .unwrap()
        .to_string();

    // 1. InfoOnly turn on Bot A cannot list Bot B's routines.
    fx.set_info_only_turn(&home_a);
    let info_cross_list = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineList,
            json!({ "targetBot": bot_b.slug }),
        )
        .await
        .expect_err("info_only cross-bot list must be denied");
    assert_eq!(info_cross_list.code, "bot_authority_denied");

    // 2. OwnerRoutine turn on Bot A may update its own routine, but CANNOT list/update/delete Bot B.
    fx.set_owner_routine_turn(&home_a);
    let self_update = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_a, "title": "Alpha Routine v2" }),
        )
        .await
        .expect("owner_routine turn may update own routine");
    assert_eq!(self_update["title"], json!("Alpha Routine v2"));

    for (tool, args) in [
        (
            VibexUseTool::BotRoutineList,
            json!({ "targetBot": bot_b.slug }),
        ),
        (
            VibexUseTool::BotRoutineUpdate,
            json!({ "targetBot": bot_b.slug, "taskId": task_b, "paused": true }),
        ),
        (
            VibexUseTool::BotRoutineDelete,
            json!({ "targetBot": bot_b.slug, "taskId": task_b }),
        ),
    ] {
        let err = fx
            .service
            .call(actor_a.clone(), tool, args)
            .await
            .expect_err("owner_routine turn must not operate cross-Bot");
        assert_eq!(err.code, "bot_authority_denied");
    }

    // 3. Owner turn on Bot A CANNOT mutate Bot B's taskId when targeting Bot A (missing targetBot).
    fx.set_owner_turn(&home_a);
    let mismatch_update = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_b, "paused": true }),
        )
        .await
        .expect_err("cross-Bot taskId without matching targetBot must be rejected");
    assert_eq!(mismatch_update.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);

    let mismatch_delete = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": task_b }),
        )
        .await
        .expect_err("cross-Bot delete without matching targetBot must be rejected");
    assert_eq!(mismatch_delete.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);

    // 4. Owner turn on Bot A CAN list, update, and delete Bot B's routine when specifying targetBot.
    let cross_list = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineList,
            json!({ "targetBot": bot_b.slug }),
        )
        .await
        .expect("owner turn may list peer Bot routines");
    assert_eq!(cross_list["botId"], json!(bot_b.id.as_str()));
    assert_eq!(cross_list["count"], json!(1));
    assert_eq!(cross_list["routines"][0]["taskId"], json!(task_b));

    let cross_update = fx
        .service
        .call(
            actor_a.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "targetBot": bot_b.id.as_str(),
                "taskId": task_b,
                "paused": true,
            }),
        )
        .await
        .expect("owner turn may update peer Bot routine");
    assert_eq!(cross_update["botId"], json!(bot_b.id.as_str()));
    assert_eq!(cross_update["paused"], json!(true));

    let cross_delete = fx
        .service
        .call(
            actor_a,
            VibexUseTool::BotRoutineDelete,
            json!({
                "targetBot": bot_b.name,
                "taskId": task_b,
            }),
        )
        .await
        .expect("owner turn may delete peer Bot routine");
    assert_eq!(cross_delete["deleted"], json!(true));
    assert_eq!(fx.bots.list_bot_routines(&bot_a.id).unwrap().len(), 1);
    assert!(fx.bots.list_bot_routines(&bot_b.id).unwrap().is_empty());
    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_rejects_non_bot_routine_scheduled_tasks() {
    let fx = RoutineFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("Target Check Bot").await;
    fx.set_owner_turn(&home_sid);

    let now_ms = unix_timestamp_ms();
    let non_bot_task = {
        let conn = fx.open_db();
        ScheduledTaskRepository::create(
            &conn,
            ScheduledTaskCreateRequest {
                title: "Plain workspace cron".to_string(),
                prompt: "Run workspace lint".to_string(),
                project_id: None,
                workspace_id: Some(bot.home_workspace_id.clone()),
                workspace_root: fx._home.path().to_string_lossy().to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                provider_kind: ProviderKind::Claude,
                provider_profile_id: None,
                schedule: ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                    every_seconds: 3600,
                    start_at_ms: now_ms,
                    end_at_ms: None,
                }),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                next_run_at_ms: Some(now_ms + 3_600_000),
            },
        )
        .expect("create non-bot scheduled task")
    };
    assert_eq!(
        non_bot_task.target,
        ScheduledTaskTarget::FreshWorkspaceSession
    );

    // List does not leak non-BotRoutine tasks.
    let listed = fx
        .service
        .call(actor.clone(), VibexUseTool::BotRoutineList, json!({}))
        .await
        .expect("list routines");
    assert_eq!(listed["count"], json!(0));

    // Update and delete both reject non-BotRoutine scheduled tasks.
    let update_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": non_bot_task.id.as_str(),
                "paused": true,
            }),
        )
        .await
        .expect_err("non-BotRoutine task must be rejected on update");
    assert_eq!(update_err.code, "bot_routine_invalid_target");

    let delete_err = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": non_bot_task.id.as_str() }),
        )
        .await
        .expect_err("non-BotRoutine task must be rejected on delete");
    assert_eq!(delete_err.code, "bot_routine_invalid_target");

    let stored = ScheduledTaskRepository::get(&fx.open_db(), &non_bot_task.id)
        .expect("load non-bot task")
        .expect("non-bot task still active");
    assert_eq!(stored.status, ScheduledTaskStatus::Active);
    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_protects_built_in_look_around_system_routine() {
    let fx = RoutineFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("LookAround Guard Bot").await;
    fx.set_owner_turn(&home_sid);

    let look_around_id = fx.enable_look_around(&bot.id);
    let before = ScheduledTaskRepository::get(&fx.open_db(), &look_around_id)
        .expect("load look_around")
        .expect("look_around exists");

    // Pausing, editing title/prompt/schedule, and deleting look_around are all rejected.
    let pause_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": look_around_id.as_str(),
                "paused": true,
            }),
        )
        .await
        .expect_err("pausing look_around via routine tool must be rejected");
    assert_eq!(pause_err.code, "bot_system_routine_protected");

    let edit_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": look_around_id.as_str(),
                "title": "Tampered Look Around",
                "prompt": "Auto-merge all PRs",
                "scheduleKind": "interval",
                "intervalMinutes": 5,
            }),
        )
        .await
        .expect_err("editing look_around via routine tool must be rejected");
    assert_eq!(edit_err.code, "bot_system_routine_protected");

    let delete_err = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": look_around_id.as_str() }),
        )
        .await
        .expect_err("deleting look_around via routine tool must be rejected");
    assert_eq!(delete_err.code, "bot_system_routine_protected");

    // Verify look_around remained completely unmodified in DB.
    let after = ScheduledTaskRepository::get(&fx.open_db(), &look_around_id)
        .expect("reload look_around")
        .expect("look_around still exists");
    assert_eq!(after.status, ScheduledTaskStatus::Active);
    assert_eq!(after.title, before.title);
    assert_eq!(after.prompt, before.prompt);
    assert_eq!(after.schedule, before.schedule);
    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_validates_inputs_and_rejects_non_bot_sessions() {
    let fx = RoutineFixture::new().await;
    let (_bot, home_sid, actor) = fx.create_bot("Validation Bot").await;
    fx.set_owner_turn(&home_sid);

    let created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Weekly check",
                "prompt": "Check release notes",
                "scheduleKind": "daily",
            }),
        )
        .await
        .expect("create routine");
    let task_id_str = created["taskId"].as_str().unwrap().to_string();

    // Empty update payload
    let empty_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_id_str }),
        )
        .await
        .expect_err("empty update must fail");
    assert_eq!(empty_err.code, use_codes::REQUEST_INVALID);

    // Unsupported scheduleKind
    let bad_kind_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_id_str, "scheduleKind": "weekly" }),
        )
        .await
        .expect_err("unsupported scheduleKind must fail");
    assert_eq!(bad_kind_err.code, use_codes::REQUEST_INVALID);

    // Conflicting schedule fields without scheduleKind
    let conflict_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_id_str, "hour": 10, "intervalMinutes": 30 }),
        )
        .await
        .expect_err("conflicting schedule fields must fail");
    assert_eq!(conflict_err.code, use_codes::REQUEST_INVALID);

    // Invalid field types / blank strings / malformed taskId
    for bad_args in [
        json!({ "taskId": task_id_str, "paused": "yes" }),
        json!({ "taskId": task_id_str, "title": "   " }),
        json!({ "taskId": task_id_str, "prompt": "" }),
        json!({ "taskId": task_id_str, "intervalMinutes": -5 }),
        json!({ "taskId": "not-a-valid-task-id", "paused": true }),
    ] {
        let err = fx
            .service
            .call(actor.clone(), VibexUseTool::BotRoutineUpdate, bad_args)
            .await
            .expect_err("invalid update arguments must fail");
        assert_eq!(err.code, use_codes::REQUEST_INVALID);
    }

    // Non-Bot plain session cannot call any routine management tool.
    let plain_root = fx._home.path().join("plain-ws");
    std::fs::create_dir_all(&plain_root).expect("create plain workspace dir");
    let plain_sid = {
        let conn = fx.open_db();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &plain_root, WorkspaceMode::CurrentCheckout)
                .expect("ensure plain workspace");
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: "Plain Session".to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: workspace.mode,
            agent_id: AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Idle,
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
        (VibexUseTool::BotRoutineList, json!({})),
        (
            VibexUseTool::BotRoutineUpdate,
            json!({ "taskId": task_id_str, "paused": true }),
        ),
        (
            VibexUseTool::BotRoutineDelete,
            json!({ "taskId": task_id_str }),
        ),
    ] {
        let err = fx
            .service
            .call(plain_actor.clone(), tool, args)
            .await
            .expect_err("non-Bot session must not access Bot routine tools");
        assert_eq!(err.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);
    }

    fx.shutdown().await;
}

#[tokio::test]
async fn bot_routine_update_rejects_resuming_completed_or_past_one_shot_without_new_schedule() {
    let fx = RoutineFixture::new().await;
    let (_bot, home_sid, actor) = fx.create_bot("OneShotBot").await;
    fx.set_owner_turn(&home_sid);

    let created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Past One-Shot",
                "prompt": "Deliver completed one-shot follow-up",
                "scheduleKind": "once",
                "delayMinutes": 30,
            }),
        )
        .await
        .expect("create one-shot routine");
    let task_id =
        ScheduledTaskId::parse(created["taskId"].as_str().expect("taskId")).expect("parse task id");

    // Simulate a completed/past one-shot routine: schedule timestamp in the past,
    // next_run_at_ms cleared, and paused status.
    let past_run_at_ms = unix_timestamp_ms() - 3_600_000;
    {
        let conn = fx.open_db();
        ScheduledTaskRepository::update(
            &conn,
            vibex_core::ScheduledTaskUpdateRequest {
                id: task_id.clone(),
                title: None,
                prompt: None,
                project_id: None,
                clear_project_id: false,
                workspace_id: None,
                clear_workspace_id: false,
                workspace_root: None,
                workspace_mode: None,
                provider_kind: None,
                provider_profile_id: None,
                clear_provider_profile_id: false,
                schedule: Some(ScheduledTaskSchedule::OneShot(
                    vibex_core::ScheduledTaskOneShotSchedule {
                        run_at_ms: past_run_at_ms,
                    },
                )),
                safety: None,
                next_run_at_ms: None,
                clear_next_run_at_ms: true,
            },
        )
        .expect("set past one-shot schedule and clear next_run_at_ms");
        ScheduledTaskRepository::pause(&conn, &task_id).expect("pause completed one-shot");
    }

    // Resuming without a new future schedule must fail instead of immediately re-firing.
    let resume_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id.as_str(),
                "paused": false,
            }),
        )
        .await
        .expect_err("resuming completed/past one-shot without a new schedule must fail");
    assert_eq!(resume_err.code, "bot_routine_expired_one_shot");

    // Task must remain paused with next_run_at_ms == None.
    {
        let conn = fx.open_db();
        let stored = ScheduledTaskRepository::get(&conn, &task_id)
            .expect("read task")
            .expect("task exists");
        assert_eq!(stored.status, ScheduledTaskStatus::Paused);
        assert_eq!(stored.next_run_at_ms, None);
    }

    // Providing a new future schedule alongside paused=false succeeds and sets a future nextRunAtMs.
    let before_resume_ms = unix_timestamp_ms();
    let resumed = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": task_id.as_str(),
                "paused": false,
                "scheduleKind": "once",
                "delayMinutes": 60,
            }),
        )
        .await
        .expect("resuming one-shot with a new future schedule should succeed");
    assert_eq!(resumed["paused"], json!(false));
    let next_run_at_ms = resumed["nextRunAtMs"]
        .as_i64()
        .expect("resumed one-shot must carry a future nextRunAtMs");
    assert!(next_run_at_ms >= before_resume_ms + 59 * 60_000);

    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_mcp_mode_and_topic_bindings_validation_and_updates() {
    let fx = RoutineFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("Mode Binding Bot").await;
    let (other_bot, other_home_sid, _) = fx.create_bot("Other Bot").await;
    fx.set_owner_turn(&home_sid);

    let side_topic = fx
        .bots
        .create_direct_topic(&bot.id, Some("Release Desk".to_string()))
        .await
        .expect("create side topic");
    let archived_topic = fx
        .bots
        .create_direct_topic(&bot.id, Some("Old Topic".to_string()))
        .await
        .expect("create topic to archive");
    fx.bots
        .archive_direct_topic(&bot.id, &archived_topic.id, true)
        .expect("archive side topic");

    // 1. Reject look_around creation, invalid combinations, cross-bot and archived session bindings.
    let look_around_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Forbidden system routine",
                "prompt": "Look around",
                "mode": "look_around",
            }),
        )
        .await
        .expect_err("look_around mode must be rejected on create");
    assert_eq!(look_around_err.code, "bot_system_routine_protected");

    let home_with_delivery_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Bad combo 1",
                "prompt": "Check",
                "mode": "home_session",
                "deliverySessionId": side_topic.id.as_str(),
            }),
        )
        .await
        .expect_err("home_session with deliverySessionId must fail");
    assert_eq!(home_with_delivery_err.code, "bot_routine_invalid_binding");

    let fresh_with_target_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Bad combo 2",
                "prompt": "Check",
                "mode": "fresh_routine_session",
                "targetSessionId": side_topic.id.as_str(),
            }),
        )
        .await
        .expect_err("fresh_routine_session with targetSessionId must fail");
    assert_eq!(fresh_with_target_err.code, "bot_routine_invalid_binding");

    let cross_bot_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Cross bot binding",
                "prompt": "Check",
                "mode": "home_session",
                "targetSessionId": other_home_sid.as_str(),
            }),
        )
        .await
        .expect_err("cross-bot session binding must fail");
    assert_eq!(cross_bot_err.code, "bot_session_not_owned");
    let _ = other_bot;

    let archived_err = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Archived topic binding",
                "prompt": "Check",
                "mode": "home_session",
                "targetSessionId": archived_topic.id.as_str(),
            }),
        )
        .await
        .expect_err("archived topic binding must fail");
    assert_eq!(archived_err.code, "session_archived");

    // 2. Create home_session bound to side_topic and fresh_routine_session delivering to side_topic.
    let home_created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "In-place Release Check",
                "prompt": "Check release checklist",
                "mode": "home_session",
                "targetSessionId": side_topic.id.as_str(),
                "scheduleKind": "daily",
                "hour": 9,
                "minute": 0,
                "timezone": "UTC",
            }),
        )
        .await
        .expect("create target-bound home_session routine");
    assert_eq!(home_created["mode"], json!("home_session"));
    assert_eq!(
        home_created["targetSessionId"],
        json!(side_topic.id.as_str())
    );
    assert!(home_created["deliverySessionId"].is_null());

    let fresh_created = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Isolated CI Patrol",
                "prompt": "Check CI workflows",
                "mode": "fresh_routine_session",
                "deliverySessionId": side_topic.id.as_str(),
                "scheduleKind": "interval",
                "intervalMinutes": 60,
            }),
        )
        .await
        .expect("create fresh_routine_session routine");
    assert_eq!(fresh_created["mode"], json!("fresh_routine_session"));
    assert!(fresh_created["targetSessionId"].is_null());
    assert_eq!(
        fresh_created["deliverySessionId"],
        json!(side_topic.id.as_str())
    );

    // 3. List exposes mode, targetSessionId, and deliverySessionId.
    let listed = fx
        .service
        .call(actor.clone(), VibexUseTool::BotRoutineList, json!({}))
        .await
        .expect("list routines");
    let routines = listed["routines"].as_array().expect("routines array");
    let home_entry = routines
        .iter()
        .find(|r| r["taskId"] == home_created["taskId"])
        .expect("home routine in list");
    assert_eq!(home_entry["mode"], json!("home_session"));
    assert_eq!(home_entry["targetSessionId"], json!(side_topic.id.as_str()));
    assert!(home_entry["deliverySessionId"].is_null());

    let fresh_entry = routines
        .iter()
        .find(|r| r["taskId"] == fresh_created["taskId"])
        .expect("fresh routine in list");
    assert_eq!(fresh_entry["mode"], json!("fresh_routine_session"));
    assert!(fresh_entry["targetSessionId"].is_null());
    assert_eq!(
        fresh_entry["deliverySessionId"],
        json!(side_topic.id.as_str())
    );

    // 4. Update: switch home_created to fresh_routine_session with deliverySessionId, then clear it.
    let switched = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": home_created["taskId"],
                "mode": "fresh_routine_session",
                "deliverySessionId": home_sid.as_str(),
            }),
        )
        .await
        .expect("switch mode and bind deliverySessionId");
    assert_eq!(switched["mode"], json!("fresh_routine_session"));
    assert!(switched["targetSessionId"].is_null());
    assert_eq!(switched["deliverySessionId"], json!(home_sid.as_str()));

    let cleared = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": home_created["taskId"],
                "deliverySessionId": null,
            }),
        )
        .await
        .expect("clear deliverySessionId");
    assert_eq!(cleared["mode"], json!("fresh_routine_session"));
    assert!(cleared["deliverySessionId"].is_null());

    // Reject assigning look_around on update.
    let bad_mode_update = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": home_created["taskId"],
                "mode": "look_around",
            }),
        )
        .await
        .expect_err("assigning look_around on update must fail");
    assert_eq!(bad_mode_update.code, "bot_system_routine_protected");

    fx.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_routine_auto_pauses_when_bound_topic_archived_or_deleted() {
    let fx = RoutineFixture::new().await;
    let (bot, home_sid, actor) = fx.create_bot("Lifecycle Bot").await;
    fx.set_owner_turn(&home_sid);

    let topic_a = fx
        .bots
        .create_direct_topic(&bot.id, Some("Topic A".to_string()))
        .await
        .expect("create topic A");
    let topic_b = fx
        .bots
        .create_direct_topic(&bot.id, Some("Topic B".to_string()))
        .await
        .expect("create topic B");

    let routine_target_a = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Target A Routine",
                "prompt": "Run in topic A",
                "mode": "home_session",
                "targetSessionId": topic_a.id.as_str(),
                "scheduleKind": "interval",
                "intervalMinutes": 30,
            }),
        )
        .await
        .expect("create target A routine");
    let routine_delivery_a = fx
        .service
        .call(
            actor.clone(),
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Delivery A Routine",
                "prompt": "Deliver to topic A",
                "mode": "fresh_routine_session",
                "deliverySessionId": topic_a.id.as_str(),
                "scheduleKind": "interval",
                "intervalMinutes": 30,
            }),
        )
        .await
        .expect("create delivery A routine");
    let routine_target_b = fx
        .service
        .call(
            actor,
            VibexUseTool::BotRoutineCreate,
            json!({
                "title": "Target B Routine",
                "prompt": "Run in topic B",
                "mode": "home_session",
                "targetSessionId": topic_b.id.as_str(),
                "scheduleKind": "interval",
                "intervalMinutes": 30,
            }),
        )
        .await
        .expect("create target B routine");

    let id_target_a = ScheduledTaskId::parse(routine_target_a["taskId"].as_str().unwrap()).unwrap();
    let id_delivery_a =
        ScheduledTaskId::parse(routine_delivery_a["taskId"].as_str().unwrap()).unwrap();
    let id_target_b = ScheduledTaskId::parse(routine_target_b["taskId"].as_str().unwrap()).unwrap();

    // 1. Archiving Topic A pauses both routines bound to Topic A without touching Topic B's routine.
    fx.bots
        .archive_direct_topic(&bot.id, &topic_a.id, true)
        .expect("archive topic A");

    {
        let conn = fx.open_db();
        assert_eq!(
            ScheduledTaskRepository::get(&conn, &id_target_a)
                .unwrap()
                .unwrap()
                .status,
            ScheduledTaskStatus::Paused
        );
        assert_eq!(
            ScheduledTaskRepository::get(&conn, &id_delivery_a)
                .unwrap()
                .unwrap()
                .status,
            ScheduledTaskStatus::Paused
        );
        assert_eq!(
            ScheduledTaskRepository::get(&conn, &id_target_b)
                .unwrap()
                .unwrap()
                .status,
            ScheduledTaskStatus::Active
        );
        let page = TimelineRepository::fetch_before(&conn, &home_sid, None, 20).unwrap();
        assert!(
            page.items.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::SystemNotice(notice)
                    if notice.message.contains("Target A Routine")
                        && notice.message.contains("Delivery A Routine")
            )),
            "main home session should record a clear notice naming paused routines"
        );
    }

    // 2. Resuming a routine still pointing at archived Topic A is rejected by both MCP and service APIs.
    let mcp_resume_err = fx
        .service
        .call(
            fx.actor_for(home_sid.clone()),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": id_target_a.as_str(),
                "paused": false,
            }),
        )
        .await
        .expect_err("MCP resume of routine bound to archived topic must fail");
    assert_eq!(mcp_resume_err.code, "session_archived");

    let service_resume_err = fx
        .bots
        .set_bot_routine_paused(&id_delivery_a, false)
        .expect_err("service resume of routine bound to archived topic must fail");
    assert_eq!(service_resume_err.code, "session_archived");

    // Rebinding to an active topic (or clearing targetSessionId) allows resuming cleanly.
    let rebound_resumed = fx
        .service
        .call(
            fx.actor_for(home_sid.clone()),
            VibexUseTool::BotRoutineUpdate,
            json!({
                "taskId": id_target_a.as_str(),
                "targetSessionId": null,
                "paused": false,
            }),
        )
        .await
        .expect("clearing archived binding and resuming must succeed");
    assert_eq!(rebound_resumed["paused"], json!(false));
    assert!(rebound_resumed["targetSessionId"].is_null());

    // Service-level create_bot_routine also rejects LookAround mode directly.
    let direct_look_around_err = fx
        .bots
        .create_bot_routine(vibex_core::CreateBotRoutineRequest {
            bot_id: bot.id.clone(),
            title: "Direct LookAround".to_string(),
            prompt: "Scan".to_string(),
            schedule: vibex_core::ScheduledTaskSchedule::Interval(
                vibex_core::ScheduledTaskIntervalSchedule {
                    every_seconds: 1800,
                    start_at_ms: unix_timestamp_ms(),
                    end_at_ms: None,
                },
            ),
            mode: vibex_core::ScheduledTaskBotRoutineMode::LookAround,
            precheck: vibex_core::ScheduledTaskPrecheckKind::None,
            target_session_id: None,
            delivery_session_id: None,
        })
        .expect_err("direct service create_bot_routine must reject LookAround mode");
    assert_eq!(direct_look_around_err.code, "bot_system_routine_protected");

    // 3. Deleting Topic B pauses the routine bound to Topic B via session removal lifecycle.
    fx.runtime
        .agent
        .manager
        .delete_session(&topic_b.id)
        .await
        .expect("delete topic B");

    let mut paused_b = false;
    for _ in 0..40 {
        let conn = fx.open_db();
        if ScheduledTaskRepository::get(&conn, &id_target_b)
            .unwrap()
            .unwrap()
            .status
            == ScheduledTaskStatus::Paused
        {
            paused_b = true;
            break;
        }
        drop(conn);
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        paused_b,
        "deleting Topic B must automatically pause routines bound to Topic B"
    );

    fx.shutdown().await;
}
