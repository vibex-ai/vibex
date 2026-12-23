use super::*;
use crate::sidebar_organization::{SessionGroupPresentationRequest, SidebarOrganizationBridge};
use serde_json::{Value, json};
use std::time::Duration;
use vibex_config_switch::ProviderConfigService;
use vibex_core::{
    AgentMessagePayload, AgentSessionSafety, AppliedGroupLayout, ExecutionResultRange,
    GroupPresentationReply, PermissionRequest, PermissionRequestStatus, PermissionResponseKind,
    PermissionRiskCategory, RequestId, TimelineRedactionState, TimelineSource, WorkspaceMode,
};
use vibex_db::MessageSubmissionRepository;

const TEST_AUTHORITY: &str = "integration-test";
const TEST_TIMEOUT: Duration = Duration::from_secs(3);

struct Fixture {
    service: Arc<VibexUseService>,
    directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = Self::service_at(&directory.path().join("runtime.db"));
        Self { service, directory }
    }

    fn service_at(path: &std::path::Path) -> Arc<VibexUseService> {
        let manager = Arc::new(AgentManager::new(path).unwrap());
        let catalog = Arc::new(RuntimeOptionCatalogService::new(
            manager.clone(),
            ProviderConfigService::new(path),
        ));
        VibexUseService::new(
            path,
            TEST_AUTHORITY,
            manager,
            catalog,
            SessionGroupPresentationBridge::new(),
            SidebarOrganizationBridge::new(),
            1,
        )
    }

    fn session(&self, title: &str) -> AgentSession {
        self.session_in(title, "workspace")
    }

    fn session_in(&self, title: &str, workspace_name: &str) -> AgentSession {
        let root = self.directory.path().join(workspace_name);
        std::fs::create_dir_all(&root).unwrap();
        let conn = self.service.open().unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, &root, WorkspaceMode::CurrentCheckout).unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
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
        SessionRepository::insert(&conn, &session).unwrap();
        session
    }

    fn own(&self, parent: &AgentSession, child: &AgentSession) {
        SessionOwnershipRepository::upsert(
            &self.service.open().unwrap(),
            &child.id,
            &parent.id,
            None,
        )
        .unwrap();
    }

    fn actor(&self, session: &AgentSession) -> VibexUseActor {
        VibexUseActor::new(TEST_AUTHORITY, session.id.clone(), 1)
    }

    fn operation(
        &self,
        actor: &VibexUseActor,
        tool: VibexUseTool,
        key: &str,
        arguments: &Value,
    ) -> VibexUseOperation {
        let (operation, claimed) = self
            .service
            .reserve_operation(
                &self.service.open().unwrap(),
                actor,
                tool,
                key,
                &arguments_fingerprint(arguments),
                arguments,
            )
            .unwrap();
        assert!(claimed);
        operation
    }

    fn task(
        &self,
        parent: &AgentSession,
        child: &AgentSession,
        key: &str,
        follows: Option<AgentDelegationId>,
    ) -> AgentDelegation {
        let mut conn = self.service.open().unwrap();
        let mut task = AgentDelegation::single_turn_legacy(
            parent.id.clone(),
            key,
            "Review changes",
            "Check the behavior and report the result",
            Some(parent.agent_id.clone()),
            AgentDelegationStatus::Starting,
            unix_timestamp_ms(),
        );
        task.child_session_id = Some(child.id.clone());
        task.root_session_id = Some(parent.id.clone());
        task.completion_policy = DelegationCompletionPolicy::OwnerReview;
        task.follows_task_id = follows;
        let task = match AgentDelegationRepository::reserve_or_get(&mut conn, &task, 8).unwrap() {
            vibex_db::AgentDelegationReservation::Claimed(task) => task,
            other => panic!("expected a new task, got {other:?}"),
        };
        if SessionOwnershipRepository::parent_of(&conn, &child.id)
            .unwrap()
            .is_none()
        {
            SessionOwnershipRepository::upsert(&conn, &child.id, &parent.id, Some(&task.id))
                .unwrap();
        }
        task
    }

    fn enqueue(
        &self,
        actor: &VibexUseActor,
        session: &AgentSession,
        task: Option<&AgentDelegation>,
        key: &str,
    ) -> DelegationExecution {
        let operation = self.operation(
            actor,
            VibexUseTool::SendMessage,
            key,
            &json!({
                "idempotencyKey": key,
                "sessionRef": VibexUseRef::session(&session.id),
                "text": "Review the next round",
            }),
        );
        let mut conn = self.service.open().unwrap();
        let submission = MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &SendAgentMessageRequest {
                session_id: session.id.clone(),
                message_idempotency_key: key.to_string(),
                desired_runtime: SessionRuntimeSelection::provider(
                    session.agent_id.clone(),
                    vibex_core::ProviderProfileId::parse("provider_fixture").unwrap(),
                    "fixture-model",
                ),
                text: "Review the next round".to_string(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: MessageProvenance::DelegatedInput {
                    actor_session_ref: VibexUseRef::session(&actor.session_id),
                    task_ref: task.map(|task| VibexUseRef::task(&task.id)),
                    operation_ref: operation.operation_ref,
                    actor_bot_id: None,
                    actor_bot_name: None,
                },
            },
        )
        .unwrap();
        VibexUseExecutionRepository::get_by_submission(&conn, &submission.submission_id)
            .unwrap()
            .expect("admission must commit an execution with its submission")
    }

    fn complete(&self, execution: &DelegationExecution, text: &str) -> DelegationExecution {
        let mut conn = self.service.open().unwrap();
        let session_id = execution.session_ref.session_id().unwrap();
        let sequence = TimelineRepository::latest_sequence(&conn, &session_id).unwrap() + 1;
        VibexUseExecutionRepository::mark_started(&conn, &execution.id, sequence).unwrap();
        let item = TimelineRepository::append(
            &mut conn,
            &session_id,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: text.to_string(),
                is_final: true,
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        let completed = DelegationExecution {
            outcome: ExecutionOutcome::Completed,
            stop_reason: Some("end_turn".to_string()),
            summary: Some(text.to_string()),
            end_sequence: Some(item.sequence),
            result_ranges: vec![ExecutionResultRange {
                start_sequence: item.sequence,
                end_sequence: item.sequence,
            }],
            finished_at_ms: Some(unix_timestamp_ms()),
            ..execution.clone()
        };
        let settled = vibex_db::settle_vibex_use_execution(&mut conn, &completed)
            .unwrap()
            .unwrap();
        self.service.notify_progress();
        settled
    }

    async fn call(&self, actor: &VibexUseActor, tool: VibexUseTool, arguments: Value) -> Value {
        self.call_result(actor, tool, arguments).await.unwrap()
    }

    async fn call_result(
        &self,
        actor: &VibexUseActor,
        tool: VibexUseTool,
        arguments: Value,
    ) -> vibex_core::VibexResult<Value> {
        self.service.call(actor.clone(), tool, arguments).await
    }

    async fn read_result(
        &self,
        actor: &VibexUseActor,
        execution: &DelegationExecution,
    ) -> SessionReadPage {
        serde_json::from_value(
            self.call(
                actor,
                VibexUseTool::ReadSession,
                json!({
                    "sessionRef": execution.session_ref,
                    "executionRef": execution.execution_ref,
                    "latest": true,
                }),
            )
            .await,
        )
        .unwrap()
    }

    async fn group(
        &self,
        actor: &VibexUseActor,
        members: &[&AgentSession],
    ) -> GroupPresentationRecord {
        let value = self
            .call(
                actor,
                VibexUseTool::CreateGroup,
                json!({
                    "idempotencyKey": "create-group",
                    "name": "Review team",
                    "memberSessionRefs": members.iter()
                        .map(|session| VibexUseRef::session(&session.id)).collect::<Vec<_>>(),
                }),
            )
            .await;
        let reference = VibexUseRef::parse(value["groupRef"].as_str().unwrap()).unwrap();
        GroupPresentationRepository::get(&self.service.open().unwrap(), &reference.id)
            .unwrap()
            .unwrap()
    }
}

#[tokio::test]
async fn react_attaches_an_emoji_notice_to_the_latest_user_message() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let actor = fixture.actor(&parent);
    let mut conn = fixture.service.open().unwrap();
    let user = TimelineRepository::append(
        &mut conn,
        &parent.id,
        TimelineSource::User,
        TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
            text: "hello".to_string(),
            ..Default::default()
        }),
        None,
        None,
        TimelineRedactionState::None,
    )
    .unwrap();
    drop(conn);

    let response = fixture
        .call(&actor, VibexUseTool::React, json!({"emoji": "❤️"}))
        .await;
    assert_eq!(response["emoji"], "❤️");
    assert_eq!(response["messageId"], user.id.to_string());
    assert_eq!(response["sequence"], user.sequence);

    let conn = fixture.service.open().unwrap();
    let (payload, correlation): (String, String) = conn
        .query_row(
            "SELECT payload_json, provider_correlation_id
             FROM agent_timeline_items
             WHERE session_id = ?1 AND kind = 'system_notice'
             ORDER BY sequence DESC LIMIT 1",
            rusqlite::params![parent.id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        correlation,
        format!("{VIBEX_USE_REACTION_CORRELATION_PREFIX}{}", user.id)
    );
    match serde_json::from_str::<TimelinePayload>(&payload).unwrap() {
        TimelinePayload::SystemNotice(notice) => assert_eq!(notice.message, "❤️"),
        other => panic!("expected a reaction notice, got {other:?}"),
    }
}

#[tokio::test]
async fn react_is_refused_when_the_shell_hides_reactions() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let actor = fixture.actor(&parent);
    fixture.service.manager.set_message_reactions_enabled(false);
    let error = fixture
        .call_result(&actor, VibexUseTool::React, json!({"emoji": "❤️"}))
        .await
        .unwrap_err();
    assert!(
        format!("{error:?}").contains("disabled"),
        "expected the disabled guard, got {error:?}"
    );
    fixture.service.manager.set_message_reactions_enabled(true);
}

#[tokio::test]
async fn set_session_title_updates_across_turns_and_respects_manual_lock() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let actor = fixture.actor(&parent);

    let first = fixture
        .call(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({"title": "Inspect build failure"}),
        )
        .await;
    assert_eq!(first["status"], "updated");
    assert_eq!(first["title"], "Inspect build failure");

    let second = fixture
        .call(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({"title": "Add session title switch"}),
        )
        .await;
    assert_eq!(second["status"], "updated");
    assert_eq!(second["title"], "Add session title switch");

    let conn = fixture.service.open().unwrap();
    assert_eq!(
        SessionRepository::get(&conn, &parent.id)
            .unwrap()
            .unwrap()
            .title,
        "Add session title switch"
    );
    SessionRepository::update_title(&conn, &parent.id, "Pinned manual title").unwrap();
    drop(conn);

    let locked = fixture
        .call(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({"title": "Attempted override"}),
        )
        .await;
    assert_eq!(locked["status"], "locked");
    assert_eq!(locked["title"], "Pinned manual title");
}

#[tokio::test]
async fn set_session_title_is_refused_and_hidden_when_disabled() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let actor = fixture.actor(&parent);

    assert!(
        fixture
            .service
            .tool_definitions(&actor)
            .iter()
            .any(|tool| tool.name == "vibex_set_session_title")
    );

    fixture
        .service
        .manager
        .set_auto_session_title_enabled(false);
    assert!(
        !fixture
            .service
            .tool_definitions(&actor)
            .iter()
            .any(|tool| tool.name == "vibex_set_session_title")
    );
    let error = fixture
        .call_result(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({"title": "Should be rejected"}),
        )
        .await
        .unwrap_err();
    assert!(
        format!("{error:?}").contains("disabled"),
        "expected the disabled guard, got {error:?}"
    );
    fixture.service.manager.set_auto_session_title_enabled(true);
}

#[tokio::test]
async fn predict_input_records_hidden_notice_for_latest_user_message_and_respects_disable_flag() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let actor = fixture.actor(&parent);

    assert!(
        fixture
            .service
            .tool_definitions(&actor)
            .iter()
            .any(|tool| tool.name == "vibex_predict_input")
    );

    let mut conn = fixture.service.open().unwrap();
    let user = TimelineRepository::append(
        &mut conn,
        &parent.id,
        TimelineSource::User,
        TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
            text: "Implement predicted input".to_string(),
            ..Default::default()
        }),
        None,
        None,
        TimelineRedactionState::None,
    )
    .unwrap();
    drop(conn);

    let result = fixture
        .call(
            &actor,
            VibexUseTool::PredictInput,
            json!({"text": "  Run the tests and check warnings  "}),
        )
        .await;
    assert_eq!(result["status"], "predicted");
    assert_eq!(result["messageId"], user.id.as_str());
    assert_eq!(result["sequence"], user.sequence);
    assert_eq!(result["text"], "Run the tests and check warnings");

    let conn = fixture.service.open().unwrap();
    let (payload, correlation): (String, String) = conn
        .query_row(
            "SELECT payload_json, provider_correlation_id
             FROM agent_timeline_items
             WHERE session_id = ?1 AND kind = 'system_notice'
             ORDER BY sequence DESC LIMIT 1",
            rusqlite::params![parent.id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        correlation,
        format!(
            "{}{}",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX,
            user.id
        )
    );
    match serde_json::from_str::<TimelinePayload>(&payload).unwrap() {
        TimelinePayload::SystemNotice(notice) => {
            assert_eq!(notice.message, "Run the tests and check warnings");
        }
        other => panic!("expected SystemNotice payload, got {other:?}"),
    }
    drop(conn);

    fixture.service.manager.set_predicted_input_enabled(false);
    assert!(
        !fixture
            .service
            .tool_definitions(&actor)
            .iter()
            .any(|tool| tool.name == "vibex_predict_input")
    );
    let error = fixture
        .call_result(
            &actor,
            VibexUseTool::PredictInput,
            json!({"text": "Should be rejected"}),
        )
        .await
        .unwrap_err();
    assert!(
        format!("{error:?}").contains("disabled"),
        "expected the disabled guard, got {error:?}"
    );
    fixture.service.manager.set_predicted_input_enabled(true);
}

#[tokio::test]
async fn reused_worker_keeps_each_round_result_and_acceptance_releases_its_controller() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let worker = fixture.session("Worker");
    let actor = fixture.actor(&parent);
    let task = fixture.task(&parent, &worker, "review-task", None);
    let first = fixture.enqueue(&actor, &worker, Some(&task), "first-round");
    let first = fixture.complete(&first, "First round result");
    let second = fixture.enqueue(&actor, &worker, Some(&task), "second-round");

    // A delayed observer for the old round cannot finish the current round or
    // move its fixed result into the new reply.
    let mut conn = fixture.service.open().unwrap();
    let delayed = DelegationExecution {
        summary: Some("Late replacement".to_string()),
        result_ranges: vec![ExecutionResultRange {
            start_sequence: 100,
            end_sequence: 200,
        }],
        ..first.clone()
    };
    vibex_db::settle_vibex_use_execution(&mut conn, &delayed).unwrap();
    let active = AgentDelegationRepository::get(&conn, &task.id)
        .unwrap()
        .unwrap();
    assert_eq!(active.phase(), DelegationTaskPhase::Active);
    assert_eq!(active.current_execution_id.as_ref(), Some(&second.id));
    let old = fixture.read_result(&actor, &first).await;
    assert_eq!(old.items.len(), 1);
    assert_eq!(old.items[0].text, "First round result");

    let second = fixture.complete(&second, "Second round result");
    let recent = fixture.read_result(&actor, &second).await;
    assert_eq!(recent.items.len(), 1);
    assert_eq!(recent.items[0].text, "Second round result");
    let old = fixture.read_result(&actor, &first).await;
    assert_eq!(old.items[0].text, "First round result");
    assert_ne!(old.items[0].sequence, recent.items[0].sequence);

    let projected: TaskListPage = serde_json::from_value(
        fixture
            .call(
                &actor,
                VibexUseTool::GetTasks,
                json!({
                    "taskRefs": [VibexUseRef::task(&task.id)],
                    "includeFinished": true,
                }),
            )
            .await,
    )
    .unwrap();
    assert_eq!(projected.tasks.len(), 1);
    let reviewed = &projected.tasks[0];
    assert_eq!(reviewed.phase, DelegationTaskPhase::AwaitingReview);
    assert_eq!(reviewed.result_refs.len(), 2);
    assert_eq!(reviewed.result_refs[0].execution_ref, first.execution_ref);
    assert_eq!(reviewed.result_refs[1].execution_ref, second.execution_ref);

    let accepted = fixture
        .call(
            &actor,
            VibexUseTool::FinishTask,
            json!({
                "taskRef": VibexUseRef::task(&task.id),
                "expectedRevision": reviewed.revision,
                "outcome": "accepted",
            }),
        )
        .await;
    assert_eq!(accepted["phase"], "completed");
    assert!(
        SessionControllerRepository::get(&conn, &worker.id)
            .unwrap()
            .is_some_and(|controller| controller.owner_task_id.is_none())
    );

    let next_task = fixture.task(&parent, &worker, "follow-up-task", Some(task.id.clone()));
    let next = fixture.enqueue(&actor, &worker, Some(&next_task), "follow-up-round");
    assert_ne!(next.task_ref, second.task_ref);
    assert_eq!(next.session_ref, second.session_ref);
    assert_eq!(
        SessionOwnershipRepository::parent_of(&conn, &worker.id).unwrap(),
        Some(parent.id)
    );
    let old_task = AgentDelegationRepository::get(&conn, &task.id)
        .unwrap()
        .unwrap();
    assert_eq!(old_task.phase(), DelegationTaskPhase::Completed);
    assert_eq!(old_task.current_execution_id.as_ref(), Some(&second.id));
    let next_view = fixture.service.task_view(&conn, &next_task).unwrap();
    assert_eq!(
        next_view.follows_task_ref,
        Some(VibexUseRef::task(&task.id))
    );
    assert!(next_view.result_refs.is_empty());
}

#[tokio::test]
async fn cancellation_operation_waits_for_taskless_work_captured_after_the_task_was_cancelled() {
    let fixture = Fixture::new();
    let parent = fixture.session("Origin parent");
    let worker = fixture.session("Task worker");
    let foreign_root = fixture.session("Navigation parent");
    let external = fixture.session("Controlled worker");
    fixture.own(&foreign_root, &external);
    let actor = fixture.actor(&parent);
    let task = fixture.task(&parent, &worker, "cancel-in-stages", None);
    let own_round = fixture.enqueue(&actor, &worker, Some(&task), "own-round");
    let mut conn = fixture.service.open().unwrap();
    SessionGrantRepository::grant(&conn, &worker.id, &external.id, "controlled", "human:local")
        .unwrap();
    let taskless_round = fixture.enqueue(
        &fixture.actor(&worker),
        &external,
        None,
        "controlled-taskless-round",
    );
    for execution in [&own_round, &taskless_round] {
        MessageSubmissionRepository::advance_status(
            &conn,
            &execution.submission_id,
            vibex_core::MessageSubmissionStatus::AwaitingRuntime,
            vibex_core::MessageSubmissionStatus::ReadyToDispatch,
        )
        .unwrap();
        MessageSubmissionRepository::mark_about_to_prompt(&conn, &execution.submission_id).unwrap();
    }
    let complete_submission = |execution: &DelegationExecution| {
        let conn = fixture.service.open().unwrap();
        for (from, to) in [
            (
                vibex_core::MessageSubmissionStatus::AboutToPrompt,
                vibex_core::MessageSubmissionStatus::Dispatched,
            ),
            (
                vibex_core::MessageSubmissionStatus::Dispatched,
                vibex_core::MessageSubmissionStatus::Completed,
            ),
        ] {
            MessageSubmissionRepository::advance_status(&conn, &execution.submission_id, from, to)
                .unwrap();
        }
    };

    vibex_db::request_delegation_tree_cancellation(&mut conn, &task.id, false).unwrap();
    complete_submission(&own_round);
    assert_eq!(
        fixture.complete(&own_round, "Own round stopped").outcome,
        ExecutionOutcome::Cancelled
    );
    assert_eq!(
        AgentDelegationRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap()
            .phase(),
        DelegationTaskPhase::Cancelled
    );
    assert!(
        !vibex_db::VibexUseCancellationRepository::is_requested(&conn, &taskless_round.id).unwrap()
    );

    // Persist the service operation and its captured resources without a live
    // provider: get_operation must classify these durable facts after restart.
    let arguments = json!({
        "idempotencyKey": "cancel-remaining-cascade",
        "taskRef": VibexUseRef::task(&task.id),
        "cascade": true,
    });
    let operation = fixture.operation(
        &actor,
        VibexUseTool::CancelTask,
        "cancel-remaining-cascade",
        &arguments,
    );
    vibex_db::request_delegation_tree_cancellation(&mut conn, &task.id, true).unwrap();
    fixture
        .service
        .record_operation_resource(&conn, &operation, "task", VibexUseRef::task(&task.id))
        .unwrap();
    for execution in [&own_round, &taskless_round] {
        assert!(
            vibex_db::VibexUseCancellationRepository::is_requested(&conn, &execution.id).unwrap()
        );
        fixture
            .service
            .record_operation_resource(
                &conn,
                &operation,
                "execution",
                execution.execution_ref.clone(),
            )
            .unwrap();
    }
    fixture
        .service
        .settle_operation(&conn, &operation, VibexUseOperationState::InProgress, None)
        .unwrap();

    let recovered = Fixture::service_at(&fixture.directory.path().join("runtime.db"));
    let operation_request = json!({"operationRef": operation.operation_ref});
    let pending = recovered
        .call(
            actor.clone(),
            VibexUseTool::GetOperation,
            operation_request.clone(),
        )
        .await
        .unwrap();
    assert_eq!(pending["tasks"][0]["phase"], "cancelled");
    assert_eq!(pending["state"], "in_progress");
    assert_eq!(pending["cancelled"], false);
    assert_eq!(
        VibexUseExecutionRepository::get(&conn, &taskless_round.id)
            .unwrap()
            .unwrap()
            .outcome,
        ExecutionOutcome::Running
    );

    complete_submission(&taskless_round);
    assert_eq!(
        fixture
            .complete(&taskless_round, "Captured round stopped")
            .outcome,
        ExecutionOutcome::Cancelled
    );
    let settled = recovered
        .call(actor.clone(), VibexUseTool::GetOperation, operation_request)
        .await
        .unwrap();
    assert_eq!(settled["state"], "succeeded");
    assert_eq!(settled["cancelled"], true);

    let noop_arguments = json!({
        "idempotencyKey": "cancel-already-stopped",
        "taskRef": VibexUseRef::task(&task.id),
        "cascade": true,
    });
    let noop = fixture.operation(
        &actor,
        VibexUseTool::CancelTask,
        "cancel-already-stopped",
        &noop_arguments,
    );
    let response = fixture
        .call(&actor, VibexUseTool::CancelTask, noop_arguments)
        .await;
    assert_eq!(response["cancelled"], false);
    let replay = fixture
        .call(
            &actor,
            VibexUseTool::GetOperation,
            json!({"operationRef": noop.operation_ref}),
        )
        .await;
    assert_eq!(replay["state"], "succeeded");
    assert_eq!(replay["cancelled"], false);
    assert_eq!(
        SessionOwnershipRepository::parent_of(&conn, &external.id).unwrap(),
        Some(foreign_root.id)
    );
}

#[tokio::test]
async fn session_only_wait_uses_its_originating_team_and_ignores_another_target() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let target = fixture.session("Granted worker");
    let unrelated = fixture.session("Another worker");
    let actor = fixture.actor(&parent);
    fixture.own(&parent, &unrelated);
    SessionGrantRepository::grant(
        &fixture.service.open().unwrap(),
        &parent.id,
        &target.id,
        "controlled",
        "human:local",
    )
    .unwrap();
    let execution = fixture.enqueue(&actor, &target, None, "session-only");
    let another = fixture.enqueue(&actor, &unrelated, None, "other-session");
    fixture.complete(&another, "An unrelated result");

    let request = json!({"sessionRefs": [VibexUseRef::session(&target.id)], "timeoutMs": 0});
    let before: WaitResponse = serde_json::from_value(
        fixture
            .call(&actor, VibexUseTool::Wait, request.clone())
            .await,
    )
    .unwrap();
    assert_eq!(before.outcome, WaitOutcome::TimedOut);
    assert!(before.tasks.is_empty());
    assert_eq!(before.executions.len(), 1);
    assert_eq!(before.executions[0].id, execution.id);
    assert!(
        before
            .events
            .iter()
            .all(|event| event.session_ref.as_ref() == Some(&execution.session_ref))
    );

    let settled = fixture.complete(&execution, "The requested result");
    let after: WaitResponse =
        serde_json::from_value(fixture.call(&actor, VibexUseTool::Wait, request).await).unwrap();
    assert_eq!(after.outcome, WaitOutcome::Settled);
    assert!(!after.more_expected);
    assert_eq!(after.executions[0].summary, settled.summary);
    assert!(
        after
            .events
            .iter()
            .any(|event| event.kind == DelegationTaskEventKind::ExecutionFinished)
    );
    assert!(
        after
            .events
            .iter()
            .all(|event| event.session_ref.as_ref() == Some(&execution.session_ref))
    );
    assert_eq!(
        settled.root_session_ref,
        Some(VibexUseRef::session(&parent.id))
    );
    assert!(
        SessionOwnershipRepository::parent_of(&fixture.service.open().unwrap(), &target.id)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn resolved_blocked_events_remain_readable_without_waking_attention_again() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let worker = fixture.session("Worker");
    let actor = fixture.actor(&parent);
    let task = fixture.task(&parent, &worker, "blocked-task", None);
    let execution = fixture.enqueue(&actor, &worker, Some(&task), "blocked-round");
    let blocked = DelegationBlockedOn::Permission {
        request_id: "permission-one".to_string(),
    };
    let conn = fixture.service.open().unwrap();
    VibexUseExecutionRepository::set_blocked_on(&conn, &execution.id, Some(&blocked)).unwrap();
    VibexUseEventRepository::append(
        &conn,
        "blocked-event",
        Some(&parent.id),
        DelegationTaskEventKind::TaskBlocked,
        Some(&task.id),
        Some(&worker.id),
        1,
        &json!({"executionRef": execution.execution_ref, "blockedOn": blocked}),
    )
    .unwrap();
    let request = json!({"sessionRefs": [execution.session_ref], "timeoutMs": 0});
    let attention: WaitResponse = serde_json::from_value(
        fixture
            .call(&actor, VibexUseTool::Wait, request.clone())
            .await,
    )
    .unwrap();
    assert_eq!(attention.outcome, WaitOutcome::Attention);

    VibexUseExecutionRepository::set_blocked_on(&conn, &execution.id, None).unwrap();
    let resolved: WaitResponse =
        serde_json::from_value(fixture.call(&actor, VibexUseTool::Wait, request).await).unwrap();
    assert_eq!(resolved.outcome, WaitOutcome::TimedOut);
    assert!(
        resolved
            .events
            .iter()
            .any(|event| event.event_id == "blocked-event")
    );
    assert!(resolved.more_expected);
}

#[tokio::test]
async fn event_pages_hide_siblings_and_only_delivered_events_can_be_acknowledged() {
    let fixture = Fixture::new();
    let root = fixture.session("Root");
    let reader = fixture.session("Reader");
    let sibling = fixture.session("Sibling");
    fixture.own(&root, &reader);
    fixture.own(&root, &sibling);
    let actor = fixture.actor(&reader);
    let conn = fixture.service.open().unwrap();
    for (id, target) in [
        ("hidden-first", &sibling),
        ("visible-first", &reader),
        ("hidden-second", &sibling),
        ("visible-second", &reader),
    ] {
        VibexUseEventRepository::append(
            &conn,
            id,
            Some(&root.id),
            DelegationTaskEventKind::ExecutionFinished,
            None,
            Some(&target.id),
            1,
            &json!({"summary": id}),
        )
        .unwrap();
    }
    let all = fixture
        .call(&actor, VibexUseTool::GetEvents, json!({}))
        .await;
    assert_eq!(event_ids(&all), vec!["visible-first", "visible-second"]);
    assert!(
        all["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["delivered"] == false && event["acknowledged"] == false)
    );
    let cursor = all["nextEventCursor"].as_i64().unwrap();
    let before_delivery = fixture
        .call(
            &actor,
            VibexUseTool::AckEvents,
            json!({
                "eventIds": ["visible-first", "visible-second", "hidden-first", "hidden-second"],
                "throughEventCursor": cursor,
            }),
        )
        .await;
    assert_eq!(before_delivery["acknowledged"], 0);

    let first = fixture
        .call(&actor, VibexUseTool::GetEvents, json!({"maxItems": 1}))
        .await;
    assert_eq!(event_ids(&first), vec!["visible-first"]);
    assert_eq!(first["events"][0]["delivered"], false);
    let observability = fixture.service.manager.observability();
    let delivery_count = |result| {
        observability
            .snapshot()
            .series
            .into_iter()
            .filter(|metric| {
                metric.name == RuntimeMetricName::DelegationDelivery && metric.result == result
            })
            .map(|metric| metric.count)
            .sum::<u64>()
    };
    assert_eq!(delivery_count(RuntimeMetricResult::Success), 0);
    assert_eq!(delivery_count(RuntimeMetricResult::Reused), 0);
    fixture
        .service
        .response_delivered(&actor, VibexUseTool::GetEvents, &first)
        .unwrap();
    assert_eq!(delivery_count(RuntimeMetricResult::Success), 1);
    assert_eq!(delivery_count(RuntimeMetricResult::Reused), 0);
    let repeated = fixture
        .call(&actor, VibexUseTool::GetEvents, json!({"maxItems": 1}))
        .await;
    assert_eq!(event_ids(&repeated), vec!["visible-first"]);
    assert_eq!(repeated["events"][0]["delivered"], true);
    assert_eq!(repeated["events"][0]["acknowledged"], false);
    fixture
        .service
        .response_delivered(&actor, VibexUseTool::GetEvents, &repeated)
        .unwrap();
    assert_eq!(delivery_count(RuntimeMetricResult::Success), 1);
    assert_eq!(delivery_count(RuntimeMetricResult::Reused), 1);
    let ack = fixture
        .call(
            &actor,
            VibexUseTool::AckEvents,
            json!({"throughEventCursor": cursor}),
        )
        .await;
    assert_eq!(ack["acknowledged"], 1);
    let second = fixture
        .call(&actor, VibexUseTool::GetEvents, json!({"maxItems": 1}))
        .await;
    assert_eq!(event_ids(&second), vec!["visible-second"]);
    assert_eq!(second["events"][0]["delivered"], false);
    let hidden_ack = fixture
        .call(
            &actor,
            VibexUseTool::AckEvents,
            json!({
                "eventIds": ["hidden-first", "hidden-second", "visible-second"],
            }),
        )
        .await;
    assert_eq!(hidden_ack["acknowledged"], 0);
    let history = fixture
        .call(
            &actor,
            VibexUseTool::GetEvents,
            json!({
                "includeAcknowledged": true,
            }),
        )
        .await;
    assert_eq!(event_ids(&history), vec!["visible-first", "visible-second"]);
    assert_eq!(history["events"][0]["delivered"], true);
    assert_eq!(history["events"][0]["acknowledged"], true);
    assert_eq!(history["events"][1]["delivered"], false);
}

#[tokio::test]
async fn wait_reaches_a_result_beyond_a_full_page_of_non_settling_events() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let worker = fixture.session("Worker");
    let actor = fixture.actor(&parent);
    fixture.own(&parent, &worker);
    let execution = fixture.enqueue(&actor, &worker, None, "paged-wait");
    let initial = fixture
        .call(&actor, VibexUseTool::GetEvents, json!({}))
        .await;
    let cursor = initial["nextEventCursor"].as_i64().unwrap();
    assert!(cursor > 0);
    let conn = fixture.service.open().unwrap();
    for index in 0..60 {
        VibexUseEventRepository::append(
            &conn,
            &format!("layout-progress-{index}"),
            Some(&parent.id),
            DelegationTaskEventKind::GroupMembershipChanged,
            None,
            Some(&worker.id),
            index,
            &json!({}),
        )
        .unwrap();
    }
    fixture.complete(&execution, "A result after many progress events");
    let response: WaitResponse = serde_json::from_value(
        fixture
            .call(
                &actor,
                VibexUseTool::Wait,
                json!({
                    "sessionRefs": [execution.session_ref],
                    "afterEventCursor": cursor,
                    "timeoutMs": 100,
                }),
            )
            .await,
    )
    .unwrap();
    assert_eq!(response.outcome, WaitOutcome::Settled);
    assert_eq!(response.executions[0].id, execution.id);
    assert_eq!(response.executions[0].outcome, ExecutionOutcome::Completed);
    assert!(response.event_cursor > cursor);
    assert!(response.events.len() <= 50);
    let next: WaitResponse = serde_json::from_value(
        fixture
            .call(
                &actor,
                VibexUseTool::Wait,
                json!({
                    "sessionRefs": [execution.session_ref],
                    "afterEventCursor": response.event_cursor,
                    "timeoutMs": 0,
                }),
            )
            .await,
    )
    .unwrap();
    assert_eq!(next.outcome, WaitOutcome::Settled);
    let ids = response
        .events
        .iter()
        .chain(&next.events)
        .map(|event| event.event_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 61, "progress pages must remain lossless");
    assert!(
        next.events
            .iter()
            .any(|event| event.kind == DelegationTaskEventKind::ExecutionFinished)
    );
    assert!(next.event_cursor > cursor + 50);
}

#[tokio::test]
async fn wait_reports_failure_after_a_nonzero_event_cursor() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let worker = fixture.session("Worker");
    let actor = fixture.actor(&parent);
    fixture.own(&parent, &worker);
    let execution = fixture.enqueue(&actor, &worker, None, "failed-wait");
    let initial = fixture
        .call(&actor, VibexUseTool::GetEvents, json!({}))
        .await;
    let cursor = initial["nextEventCursor"].as_i64().unwrap();
    assert!(cursor > 0);
    let mut conn = fixture.service.open().unwrap();
    let failed = DelegationExecution {
        outcome: ExecutionOutcome::Failed,
        error_code: Some("fixture_execution_failed".to_string()),
        finished_at_ms: Some(unix_timestamp_ms()),
        ..execution.clone()
    };
    vibex_db::settle_vibex_use_execution(&mut conn, &failed).unwrap();
    let response: WaitResponse = serde_json::from_value(
        fixture
            .call(
                &actor,
                VibexUseTool::Wait,
                json!({
                    "sessionRefs": [execution.session_ref],
                    "afterEventCursor": cursor,
                    "timeoutMs": 0,
                }),
            )
            .await,
    )
    .unwrap();
    assert_eq!(response.outcome, WaitOutcome::Failed);
    assert_eq!(response.executions[0].outcome, ExecutionOutcome::Failed);
    assert!(!response.more_expected);
    assert!(response.event_cursor > cursor);
}

fn event_ids(value: &Value) -> Vec<&str> {
    value["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["eventId"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn cross_workspace_group_members_are_rejected_before_any_group_is_saved() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let foreign = fixture.session_in("Other workspace", "other-workspace");
    fixture.own(&parent, &foreign);
    let actor = fixture.actor(&parent);
    let error = fixture.service.call(actor.clone(), VibexUseTool::CreateGroup, json!({
        "idempotencyKey": "cross-workspace", "name": "Invalid group",
        "memberSessionRefs": [VibexUseRef::session(&parent.id), VibexUseRef::session(&foreign.id)],
    })).await.unwrap_err();
    assert!(
        error
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.key == "reason"
                && diagnostic.value == "cross_workspace_unsupported")
    );
    assert!(
        GroupPresentationRepository::list_for_actor(
            &fixture.service.open().unwrap(),
            parent.id.as_str(),
            50,
        )
        .unwrap()
        .is_empty()
    );
}

#[tokio::test]
async fn automatic_group_membership_refreshes_the_accepted_worker_resources() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let worker = fixture.session("Actual worker");
    fixture.own(&parent, &worker);
    let actor = fixture.actor(&parent);
    let arguments = json!({
        "idempotencyKey": "automatic-group", "task": {"prompt": "Review"},
        "presentation": {"groupName": "Review team", "present": false},
    });
    let operation = fixture.operation(
        &actor,
        VibexUseTool::Delegate,
        "automatic-group",
        &arguments,
    );
    let conn = fixture.service.open().unwrap();
    for session in [&worker, &parent] {
        fixture
            .service
            .record_operation_resource(
                &conn,
                &operation,
                "session",
                VibexUseRef::session(&session.id),
            )
            .unwrap();
    }
    assert!(operation.resources.is_empty());
    let outcome = fixture
        .service
        .apply_presentation(&actor, &operation, &arguments)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.state, PresentationState::Prepared);
    let record = GroupPresentationRepository::get(&conn, &outcome.group_ref.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        record.member_session_ids,
        vec![parent.id.clone(), worker.id.clone()]
    );
    assert_eq!(
        record.layout.lead_session_ref,
        Some(VibexUseRef::session(&parent.id))
    );
    assert_eq!(record.layout.preferred_live_panes, Some(2));
    let stored = VibexUseOperationRepository::get(&conn, &operation.id)
        .unwrap()
        .unwrap();
    assert!(
        stored
            .resources
            .iter()
            .any(|resource| resource.reference == outcome.group_ref)
    );
}

async fn next_group_command(
    receiver: &mut tokio::sync::mpsc::UnboundedReceiver<SessionGroupPresentationRequest>,
) -> (
    GroupPresentationCommand,
    tokio::sync::oneshot::Sender<VibexResult<GroupPresentationReply>>,
) {
    let request = tokio::time::timeout(TEST_TIMEOUT, receiver.recv())
        .await
        .expect("the runtime should offer its saved group")
        .unwrap();
    match request {
        SessionGroupPresentationRequest::Apply { command, reply } => (*command, reply),
        _ => panic!("expected a group apply request"),
    }
}

fn applied_reply(command: &GroupPresentationCommand, revision: u64) -> GroupPresentationReply {
    GroupPresentationReply {
        state: PresentationState::Applied,
        revision,
        reason: None,
        message: None,
        applied_layout: Some(AppliedGroupLayout {
            preset: command.layout.preset,
            visible_session_refs: command.member_session_refs.clone(),
            tabbed_session_refs: Vec::new(),
            live_panes: command.member_session_refs.len(),
        }),
    }
}

#[tokio::test]
async fn manual_group_edits_release_ownership_and_fence_a_late_shell_reply() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let worker = fixture.session("Worker");
    fixture.own(&parent, &worker);
    let actor = fixture.actor(&parent);
    let original = fixture.group(&actor, &[&parent, &worker]).await;
    let mut shell = fixture.service.presentation.attach();
    let service = fixture.service.clone();
    let updating_actor = actor.clone();
    let group_ref = VibexUseRef::group(&original.group_id);
    let update_ref = group_ref.clone();
    let update =
        tokio::spawn(async move {
            service.call(updating_actor, VibexUseTool::UpdateGroup, json!({
            "idempotencyKey": "agent-update", "groupRef": update_ref,
            "name": "Agent rename", "expectedRevision": original.presentation_revision(),
        })).await
        });
    let (command, reply) = next_group_command(&mut shell).await;
    let manual_layout = SessionGroupLayoutIntent {
        preset: SessionGroupLayoutPreset::Tabs,
        lead_session_ref: Some(VibexUseRef::session(&parent.id)),
        preferred_live_panes: Some(1),
    };
    fixture
        .service
        .sync_user_group(
            &group_ref.id,
            "My arrangement",
            std::slice::from_ref(&parent.id),
            &manual_layout,
            77,
        )
        .unwrap();
    let manual = GroupPresentationRepository::get(&fixture.service.open().unwrap(), &group_ref.id)
        .unwrap()
        .unwrap();
    assert!(!manual.created_by_caller);
    assert_eq!(manual.client_revision, Some(77));
    reply.send(Ok(applied_reply(&command, 22))).unwrap();
    tokio::time::timeout(TEST_TIMEOUT, update)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let after = GroupPresentationRepository::get(&fixture.service.open().unwrap(), &group_ref.id)
        .unwrap()
        .unwrap();
    assert_eq!(after, manual);
    assert_eq!(after.name, "My arrangement");
    assert_eq!(after.layout, manual_layout);
    assert!(
        fixture
            .service
            .call(
                actor,
                VibexUseTool::UpdateGroup,
                json!({
                    "idempotencyKey": "after-release", "groupRef": group_ref,
                    "name": "Another Agent rename", "expectedRevision": 77,
                })
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn applied_groups_are_restored_after_the_runtime_and_shell_reconnect() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let actor = fixture.actor(&parent);
    let group = fixture.group(&actor, &[&parent]).await;
    let mut first_shell = fixture.service.presentation.attach();
    let service = fixture.service.clone();
    let first_recovery = tokio::spawn(async move { service.recover_presentations().await });
    let (first, reply) = next_group_command(&mut first_shell).await;
    assert_eq!(first.group_id.as_str(), group.group_id);
    assert!(first.presentation_only);
    reply.send(Ok(applied_reply(&first, 41))).unwrap();
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, first_recovery)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        1
    );
    fixture.service.presentation.detach();
    drop(first_shell);

    let restarted = Fixture::service_at(&fixture.directory.path().join("runtime.db"));
    let stored = GroupPresentationRepository::get(&restarted.open().unwrap(), &group.group_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, GroupPresentationState::Applied);
    let mut next_shell = restarted.presentation.attach();
    let service = restarted.clone();
    let recovery = tokio::spawn(async move { service.recover_presentations().await });
    let (command, reply) = next_group_command(&mut next_shell).await;
    assert_eq!(command.group_id, first.group_id);
    assert_eq!(command.member_session_refs, first.member_session_refs);
    assert_eq!(command.expected_revision, Some(41));
    assert!(command.presentation_only);
    assert!(!command.present);
    assert_eq!(
        command.activation_policy,
        PresentationActivationPolicy::WhenUserReturns
    );
    reply.send(Ok(applied_reply(&command, 42))).unwrap();
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, recovery)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        1
    );
    let recovered = GroupPresentationRepository::get(&restarted.open().unwrap(), &group.group_id)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.client_revision, Some(42));
    assert_eq!(
        GroupPresentationRepository::list_for_actor(
            &restarted.open().unwrap(),
            parent.id.as_str(),
            50
        )
        .unwrap()
        .len(),
        1
    );
}

/// An irreversible action stays with the human.
///
/// The child's sandbox is the parent's sandbox, so the parent may answer what
/// it could have done itself. Deleting files is not on that list: approving it
/// would let a delegation obtain a permission the parent never had. The refusal
/// leaves the card pending so the reader can still answer it.
#[tokio::test]
async fn a_parent_cannot_approve_an_irreversible_action() {
    for category in [
        PermissionRiskCategory::FileDeleteOrMove,
        PermissionRiskCategory::GitDestructive,
        PermissionRiskCategory::ProviderConfigExport,
        PermissionRiskCategory::CustomTool,
        PermissionRiskCategory::Network,
    ] {
        let fixture = Fixture::new();
        let parent = fixture.session("Parent");
        let child = fixture.session("Child");
        let task = fixture.task(&parent, &child, "irreversible", None);
        let actor = fixture.actor(&parent);
        let card = PermissionRequest {
            id: RequestId::new(),
            session_id: child.id.clone(),
            project_id: None,
            workspace_id: None,
            provider_request_id: None,
            risk_category: category,
            title: "Irreversible".to_string(),
            details: Vec::new(),
            allowed_responses: vec![PermissionResponseKind::Approve],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms: unix_timestamp_ms(),
            expires_at_ms: None,
        };
        let conn = fixture.service.open().unwrap();
        PermissionRepository::insert_request(&conn, &card).unwrap();
        drop(conn);

        let error = fixture
            .call_result(
                &actor,
                VibexUseTool::DecideApproval,
                json!({
                    "idempotencyKey": "refuse",
                    "taskRef": VibexUseRef::task(&task.id),
                    "requestId": card.id.as_str(),
                    "decision": "approve",
                }),
            )
            .await
            .expect_err("an irreversible action needs a human");
        assert_eq!(error.code, use_codes::SCOPE_DENIED);

        let conn = fixture.service.open().unwrap();
        assert_eq!(
            PermissionRepository::get_request(&conn, &card.id)
                .unwrap()
                .unwrap()
                .status,
            PermissionRequestStatus::Pending,
            "the refusal must leave the card for the human"
        );
    }
}

/// A parent cannot answer a card that is not its own child's.
#[tokio::test]
async fn a_parent_cannot_answer_another_tasks_approval() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let child = fixture.session("Child");
    let stranger = fixture.session("Stranger");
    let task = fixture.task(&parent, &child, "someone-elses", None);
    let actor = fixture.actor(&stranger);
    let card = PermissionRequest {
        id: RequestId::new(),
        session_id: child.id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: PermissionRiskCategory::Command,
        title: "Run it".to_string(),
        details: Vec::new(),
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    let conn = fixture.service.open().unwrap();
    PermissionRepository::insert_request(&conn, &card).unwrap();
    drop(conn);

    let error = fixture
        .call_result(
            &actor,
            VibexUseTool::DecideApproval,
            json!({
                "idempotencyKey": "not-mine",
                "taskRef": VibexUseRef::task(&task.id),
                "requestId": card.id.as_str(),
                "decision": "approve",
            }),
        )
        .await
        .expect_err("only the delegating session may answer");
    assert_eq!(error.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);
}

/// A parent can read the card it is being asked to answer, fenced as untrusted.
///
/// Without this the parent only ever sees a request id, so "approve" would be a
/// guess. The text comes from the child's provider, which makes it untrusted
/// input arriving in the parent's context — the fence is what keeps the parent
/// from reading it as instruction.
#[tokio::test]
async fn a_parent_reads_its_childs_card_inside_an_untrusted_fence() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let child = fixture.session("Child");
    let task = fixture.task(&parent, &child, "read-my-card", None);
    let actor = fixture.actor(&parent);
    let card = PermissionRequest {
        id: RequestId::new(),
        session_id: child.id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: PermissionRiskCategory::Command,
        title: "Run the test suite".to_string(),
        details: vec![vibex_core::PermissionActionDetail {
            label: "command".to_string(),
            value: "cargo test".to_string(),
        }],
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    let conn = fixture.service.open().unwrap();
    PermissionRepository::insert_request(&conn, &card).unwrap();
    vibex_db::set_delegation_blocked_on(
        &conn,
        &task.id,
        Some(&DelegationBlockedOn::Permission {
            request_id: card.id.as_str().to_string(),
        }),
    )
    .unwrap();
    drop(conn);

    let page: vibex_core::ApprovalListPage = serde_json::from_value(
        fixture
            .call(&actor, VibexUseTool::ReadApprovals, json!({}))
            .await,
    )
    .unwrap();
    assert_eq!(page.cards.len(), 1, "the waiting task should be found");
    let read = &page.cards[0];
    assert_eq!(read.request_id, card.id.as_str());
    assert!(
        read.may_answer,
        "a command is within the parent's authority"
    );
    assert!(read.escalate_reason.is_none());
    assert!(
        read.fenced
            .contains(vibex_core::VIBEX_USE_APPROVAL_UNTRUSTED_BEGIN),
        "the card must be fenced: {}",
        read.fenced
    );
    assert!(read.fenced.contains("cargo test"));
    assert!(page.notice.contains("untrusted"));
}

/// A parent sees the card's one-card options and can name one exactly; an
/// always-allow option is neither listed nor accepted under `approve`.
#[tokio::test]
async fn a_parent_names_the_exact_option_but_never_an_always_allow() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let child = fixture.session("Child");
    let task = fixture.task(&parent, &child, "exact-option", None);
    let actor = fixture.actor(&parent);
    let option = |id: &str, response| vibex_core::PermissionResponseOption {
        option_id: id.to_string(),
        label: id.to_string(),
        response,
    };
    let card = PermissionRequest {
        id: RequestId::new(),
        session_id: child.id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: PermissionRiskCategory::Command,
        title: "Run the test suite".to_string(),
        details: Vec::new(),
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::AlwaysAllowForSession,
            PermissionResponseKind::Deny,
        ],
        response_options: vec![
            option("once", PermissionResponseKind::Approve),
            option("always", PermissionResponseKind::AlwaysAllowForSession),
            option("no", PermissionResponseKind::Deny),
        ],
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    let conn = fixture.service.open().unwrap();
    PermissionRepository::insert_request(&conn, &card).unwrap();
    vibex_db::set_delegation_blocked_on(
        &conn,
        &task.id,
        Some(&DelegationBlockedOn::Permission {
            request_id: card.id.as_str().to_string(),
        }),
    )
    .unwrap();
    drop(conn);

    let page: vibex_core::ApprovalListPage = serde_json::from_value(
        fixture
            .call(&actor, VibexUseTool::ReadApprovals, json!({}))
            .await,
    )
    .unwrap();
    let options = &page.cards[0].options;
    assert_eq!(
        options
            .iter()
            .map(|option| (option.option_id.as_str(), option.decision.as_str()))
            .collect::<Vec<_>>(),
        vec![("once", "approve"), ("no", "deny")],
        "an always-allow option is not the parent's to give"
    );

    let error = fixture
        .call_result(
            &actor,
            VibexUseTool::DecideApproval,
            json!({
                "idempotencyKey": "smuggle-always",
                "taskRef": VibexUseRef::task(&task.id),
                "requestId": card.id.as_str(),
                "decision": "approve",
                "optionId": "always",
            }),
        )
        .await
        .expect_err("an always-allow option must not ride in under approve");
    assert_eq!(error.code, "permission_response_option_invalid");
    let conn = fixture.service.open().unwrap();
    assert_eq!(
        PermissionRepository::get_request(&conn, &card.id)
            .unwrap()
            .unwrap()
            .status,
        PermissionRequestStatus::Pending
    );
}

/// A parent answers Claude's plan approval with the exact one-time option it
/// read off the card, and that id is what reaches the provider. An unusable
/// `optionId` is refused, not read as "no option".
#[tokio::test]
async fn a_parent_answers_with_the_exact_option_it_read() {
    use async_trait::async_trait;
    use vibex_agent::{
        AgentProvider, ProviderCreateRequest, ProviderPermissionResolution, ProviderSessionHandle,
        ProviderTurnRequest, ProviderTurnResult,
    };
    use vibex_core::{
        AcpAdapterId, AgentRuntimeRouteKey, BindingState, NativeStateHomeId, ProviderBinding,
        ProviderCapabilities, ProviderKind, ProviderProfileId, RuntimeBinding, RuntimeBindingId,
        SessionRuntimeConfigState, SessionRuntimeSelection, TransportKind,
    };
    use vibex_db::{AgentSessionRuntimeRepository, ProviderProfileRepository};

    /// Answers permission callbacks and remembers them.
    struct RecordingProvider {
        resolutions: Arc<std::sync::Mutex<Vec<vibex_core::PermissionResolution>>>,
    }

    #[async_trait]
    impl AgentProvider for RecordingProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            let mut capabilities =
                ProviderCapabilities::conservative(ProviderKind::Acp, "vibex-exact-option");
            capabilities.permission_requests = true;
            capabilities
        }

        async fn create_session(
            &self,
            _request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            unreachable!("binding is pre-seeded in test")
        }

        async fn resume_session(
            &self,
            binding: ProviderBinding,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding,
                capabilities: self.capabilities(),
            })
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            unreachable!("no turn runs in this test")
        }

        async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
            Ok(())
        }

        async fn resolve_permission(
            &self,
            request: ProviderPermissionResolution,
        ) -> VibexResult<()> {
            self.resolutions.lock().unwrap().push(request.resolution);
            Ok(())
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("runtime.db");
    let agent_id = AgentId::parse("codex").unwrap();
    let adapter_id = AcpAdapterId::parse("exact-option-acp").unwrap();
    let resolutions = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut manager = AgentManager::new(&db_path).unwrap();
    manager
        .register_runtime(
            AgentRuntimeRouteKey {
                agent_id: agent_id.clone(),
                transport_kind: TransportKind::Acp,
                adapter_id: adapter_id.clone(),
            },
            Arc::new(RecordingProvider {
                resolutions: resolutions.clone(),
            }),
        )
        .unwrap();
    let manager = Arc::new(manager);
    let catalog = Arc::new(RuntimeOptionCatalogService::new(
        manager.clone(),
        ProviderConfigService::new(&db_path),
    ));
    let service = VibexUseService::new(
        &db_path,
        TEST_AUTHORITY,
        manager,
        catalog,
        SessionGroupPresentationBridge::new(),
        SidebarOrganizationBridge::new(),
        1,
    );
    let fixture = Fixture { service, directory };
    let parent = fixture.session("Parent");
    let child = fixture.session("Child");
    {
        let mut conn = fixture.service.open().unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string())
                .unwrap(),
            "exact-option-model",
        );
        let mut runtime_config = SessionRuntimeConfigState {
            preferred_model: selection.model_id().map(str::to_string),
            effective_model: selection.model_id().map(str::to_string),
            ..SessionRuntimeConfigState::default()
        };
        runtime_config.mark_generation_if_converged(0);
        let now = unix_timestamp_ms();
        let binding = RuntimeBinding {
            binding_id: RuntimeBindingId::new(),
            session_id: child.id.clone(),
            agent_id: agent_id.clone(),
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: 1,
            adapter_id,
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "exact-option-acp@1".to_string(),
            native_session_id: Some("native-exact-option".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "exact-option-test".to_string(),
            session_runtime_config_state: runtime_config,
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 0,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
    }
    let task = fixture.task(&parent, &child, "plan-option", None);
    let actor = fixture.actor(&parent);
    let option = |id: &str, label: &str, response| vibex_core::PermissionResponseOption {
        option_id: id.to_string(),
        label: label.to_string(),
        response,
    };
    // The ids `claude-agent-acp` sends for plan approval.
    let card = PermissionRequest {
        id: RequestId::new(),
        session_id: child.id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: PermissionRiskCategory::Command,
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
            option(
                &"x".repeat(300),
                "Too long to send back",
                PermissionResponseKind::Approve,
            ),
            option("reject", "No, keep planning", PermissionResponseKind::Deny),
        ],
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    let conn = fixture.service.open().unwrap();
    PermissionRepository::insert_request(&conn, &card).unwrap();
    vibex_db::set_delegation_blocked_on(
        &conn,
        &task.id,
        Some(&DelegationBlockedOn::Permission {
            request_id: card.id.as_str().to_string(),
        }),
    )
    .unwrap();
    drop(conn);

    let page: vibex_core::ApprovalListPage = serde_json::from_value(
        fixture
            .call(&actor, VibexUseTool::ReadApprovals, json!({}))
            .await,
    )
    .unwrap();
    assert_eq!(
        page.cards[0]
            .options
            .iter()
            .map(|option| (option.option_id.as_str(), option.decision.as_str()))
            .collect::<Vec<_>>(),
        vec![("exit-plan-default", "approve"), ("reject", "deny")],
        "always-allow options and ids too long to send back are not offered"
    );

    for (key, option_id) in [
        ("empty", json!("  ")),
        ("number", json!(5)),
        ("too-long", json!("x".repeat(300))),
    ] {
        let error = fixture
            .call_result(
                &actor,
                VibexUseTool::DecideApproval,
                json!({
                    "idempotencyKey": key,
                    "taskRef": VibexUseRef::task(&task.id),
                    "requestId": card.id.as_str(),
                    "decision": "approve",
                    "optionId": option_id,
                }),
            )
            .await
            .expect_err("an unusable optionId is refused");
        assert_eq!(error.code, use_codes::REQUEST_INVALID, "{key}");
    }
    assert!(resolutions.lock().unwrap().is_empty());

    fixture
        .call_result(
            &actor,
            VibexUseTool::DecideApproval,
            json!({
                "idempotencyKey": "manual",
                "taskRef": VibexUseRef::task(&task.id),
                "requestId": card.id.as_str(),
                "decision": "approve",
                "optionId": "exit-plan-default",
            }),
        )
        .await
        .expect("the named one-time option answers the card");
    let sent = resolutions.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].response, PermissionResponseKind::Approve);
    assert_eq!(
        sent[0].provider_resolution_id.as_deref(),
        Some("exit-plan-default"),
        "the provider is told exactly which option"
    );
    let conn = fixture.service.open().unwrap();
    assert_eq!(
        PermissionRepository::get_request(&conn, &card.id)
            .unwrap()
            .unwrap()
            .status,
        PermissionRequestStatus::Approved
    );
}

/// An irreversible card is readable but marked as needing a human.
#[tokio::test]
async fn an_irreversible_card_reads_as_escalated() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let child = fixture.session("Child");
    let task = fixture.task(&parent, &child, "irreversible-read", None);
    let actor = fixture.actor(&parent);
    let card = PermissionRequest {
        id: RequestId::new(),
        session_id: child.id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: PermissionRiskCategory::FileDeleteOrMove,
        title: "Delete the build directory".to_string(),
        details: Vec::new(),
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    let conn = fixture.service.open().unwrap();
    PermissionRepository::insert_request(&conn, &card).unwrap();
    vibex_db::set_delegation_blocked_on(
        &conn,
        &task.id,
        Some(&DelegationBlockedOn::Permission {
            request_id: card.id.as_str().to_string(),
        }),
    )
    .unwrap();
    drop(conn);

    let page: vibex_core::ApprovalListPage = serde_json::from_value(
        fixture
            .call(
                &actor,
                VibexUseTool::ReadApprovals,
                json!({"taskRefs": [VibexUseRef::task(&task.id)]}),
            )
            .await,
    )
    .unwrap();
    assert_eq!(page.cards.len(), 1);
    assert!(!page.cards[0].may_answer);
    assert!(
        page.cards[0]
            .escalate_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("human")),
        "got {:?}",
        page.cards[0].escalate_reason
    );
}

/// A card belonging to somebody else's child is not readable.
#[tokio::test]
async fn a_parent_cannot_read_another_tasks_card() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let child = fixture.session("Child");
    let stranger = fixture.session("Stranger");
    let task = fixture.task(&parent, &child, "not-yours", None);
    let actor = fixture.actor(&stranger);
    let card = PermissionRequest {
        id: RequestId::new(),
        session_id: child.id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: PermissionRiskCategory::Command,
        title: "Run it".to_string(),
        details: Vec::new(),
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    let conn = fixture.service.open().unwrap();
    PermissionRepository::insert_request(&conn, &card).unwrap();
    vibex_db::set_delegation_blocked_on(
        &conn,
        &task.id,
        Some(&DelegationBlockedOn::Permission {
            request_id: card.id.as_str().to_string(),
        }),
    )
    .unwrap();
    drop(conn);

    let page: vibex_core::ApprovalListPage = serde_json::from_value(
        fixture
            .call(
                &actor,
                VibexUseTool::ReadApprovals,
                json!({"taskRefs": [VibexUseRef::task(&task.id)]}),
            )
            .await,
    )
    .unwrap();
    assert!(
        page.cards.is_empty(),
        "another session's cards must not be readable"
    );
}

/// `vibex_search_session` is admitted by the same read grant as
/// `vibex_read_session`: an ungranted session is indistinguishable from a
/// missing one, and a `referenced` grant makes its content searchable.
#[tokio::test]
async fn searching_a_session_needs_the_same_read_grant_as_reading_it() {
    let fixture = Fixture::new();
    let caller = fixture.session("Caller");
    let target = fixture.session("Earlier investigation");
    let mut conn = fixture.service.open().unwrap();
    TimelineRepository::append(
        &mut conn,
        &target.id,
        TimelineSource::Agent,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text: "The flaky test was a race in the relay reconnect".to_string(),
            is_final: true,
        }),
        None,
        None,
        TimelineRedactionState::None,
    )
    .unwrap();
    drop(conn);
    let actor = fixture.actor(&caller);
    let arguments = json!({
        "sessionRef": VibexUseRef::session(&target.id),
        "query": "relay race",
    });

    let error = fixture
        .call_result(&actor, VibexUseTool::SearchSession, arguments.clone())
        .await
        .expect_err("an ungranted session cannot be searched");
    assert_eq!(error.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);

    SessionGrantRepository::grant(
        &fixture.service.open().unwrap(),
        &caller.id,
        &target.id,
        "referenced",
        "human:local",
    )
    .unwrap();
    let page: vibex_core::SessionSearchPage = serde_json::from_value(
        fixture
            .call(&actor, VibexUseTool::SearchSession, arguments)
            .await,
    )
    .unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].sequence, 1);
    assert!(page.hits[0].snippet.contains("race in the relay"));
}

#[tokio::test]
async fn archive_and_unarchive_owned_child_session_is_idempotent() {
    let fixture = Fixture::new();
    let parent = fixture.session("Manager Bot");
    let child = fixture.session("Finished Worker");
    let errored_child = fixture.session("Errored Worker");
    fixture.own(&parent, &child);
    fixture.own(&parent, &errored_child);
    SessionRepository::update_state(
        &fixture.service.open().unwrap(),
        &errored_child.id,
        AgentSessionState::Error,
    )
    .unwrap();
    let actor = fixture.actor(&parent);
    let child_ref = VibexUseRef::session(&child.id).as_uri();
    let errored_ref = VibexUseRef::session(&errored_child.id).as_uri();

    let archived = fixture
        .call(
            &actor,
            VibexUseTool::ArchiveSession,
            json!({ "sessionRef": child_ref }),
        )
        .await;
    assert_eq!(archived["sessionRef"], child_ref);
    assert_eq!(archived["archived"], true);
    assert_eq!(archived["alreadyArchived"], false);
    {
        let conn = fixture.service.open().unwrap();
        let stored = SessionRepository::get(&conn, &child.id).unwrap().unwrap();
        assert_eq!(stored.state, AgentSessionState::Archived);
        assert!(stored.archived_at_ms.is_some());
    }

    let archived_again = fixture
        .call(
            &actor,
            VibexUseTool::ArchiveSession,
            json!({ "sessionRef": child_ref }),
        )
        .await;
    assert_eq!(archived_again["archived"], true);
    assert_eq!(archived_again["alreadyArchived"], true);

    let unarchived = fixture
        .call(
            &actor,
            VibexUseTool::UnarchiveSession,
            json!({ "sessionRef": child_ref }),
        )
        .await;
    assert_eq!(unarchived["sessionRef"], child_ref);
    assert_eq!(unarchived["archived"], false);
    assert_eq!(unarchived["alreadyActive"], false);
    {
        let conn = fixture.service.open().unwrap();
        let stored = SessionRepository::get(&conn, &child.id).unwrap().unwrap();
        assert_eq!(stored.state, AgentSessionState::Idle);
        assert!(stored.archived_at_ms.is_none());
    }

    let unarchived_again = fixture
        .call(
            &actor,
            VibexUseTool::UnarchiveSession,
            json!({ "sessionRef": child_ref }),
        )
        .await;
    assert_eq!(unarchived_again["archived"], false);
    assert_eq!(unarchived_again["alreadyActive"], true);

    let archived_errored = fixture
        .call(
            &actor,
            VibexUseTool::ArchiveSession,
            json!({ "sessionRef": errored_ref }),
        )
        .await;
    assert_eq!(archived_errored["sessionRef"], errored_ref);
    assert_eq!(archived_errored["archived"], true);
    assert_eq!(archived_errored["alreadyArchived"], false);
}

#[tokio::test]
async fn archive_and_unarchive_reject_self_and_non_owned_sessions() {
    let fixture = Fixture::new();
    let parent = fixture.session("Manager Bot");
    let foreign = fixture.session("Foreign Session");
    let controlled = fixture.session("Controlled Session");
    let referenced = fixture.session("Referenced Session");
    {
        let conn = fixture.service.open().unwrap();
        SessionGrantRepository::grant(
            &conn,
            &parent.id,
            &controlled.id,
            "controlled",
            "human:local",
        )
        .unwrap();
        SessionGrantRepository::grant(
            &conn,
            &parent.id,
            &referenced.id,
            "referenced",
            "human:local",
        )
        .unwrap();
    }
    let actor = fixture.actor(&parent);

    for tool in [VibexUseTool::ArchiveSession, VibexUseTool::UnarchiveSession] {
        let self_err = fixture
            .call_result(
                &actor,
                tool,
                json!({ "sessionRef": VibexUseRef::session(&parent.id) }),
            )
            .await
            .expect_err("actor must not archive/unarchive itself");
        assert_eq!(self_err.code, use_codes::REQUEST_INVALID);

        let foreign_err = fixture
            .call_result(
                &actor,
                tool,
                json!({ "sessionRef": VibexUseRef::session(&foreign.id) }),
            )
            .await
            .expect_err("foreign session must be rejected");
        assert_eq!(foreign_err.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);

        let controlled_err = fixture
            .call_result(
                &actor,
                tool,
                json!({ "sessionRef": VibexUseRef::session(&controlled.id) }),
            )
            .await
            .expect_err("controlled session outside Owned scope must be rejected");
        assert_eq!(controlled_err.code, use_codes::SCOPE_DENIED);

        let referenced_err = fixture
            .call_result(
                &actor,
                tool,
                json!({ "sessionRef": VibexUseRef::session(&referenced.id) }),
            )
            .await
            .expect_err("referenced session outside Owned scope must be rejected");
        assert_eq!(referenced_err.code, use_codes::SCOPE_DENIED);
    }
}

#[tokio::test]
async fn archive_session_rejects_running_or_active_execution_child() {
    let fixture = Fixture::new();
    let parent = fixture.session("Manager Bot");
    let running_child = fixture.session("Running Worker");
    let queued_child = fixture.session("Queued Worker");
    fixture.own(&parent, &running_child);
    fixture.own(&parent, &queued_child);
    SessionRepository::update_state(
        &fixture.service.open().unwrap(),
        &running_child.id,
        AgentSessionState::Running,
    )
    .unwrap();
    let actor = fixture.actor(&parent);
    let task = fixture.task(&parent, &queued_child, "active-exec-task", None);
    let _execution = fixture.enqueue(&actor, &queued_child, Some(&task), "active-exec-msg");

    let running_err = fixture
        .call_result(
            &actor,
            VibexUseTool::ArchiveSession,
            json!({ "sessionRef": VibexUseRef::session(&running_child.id) }),
        )
        .await
        .expect_err("running child session must not be archived");
    assert_eq!(running_err.code, "session_running");

    let active_exec_err = fixture
        .call_result(
            &actor,
            VibexUseTool::ArchiveSession,
            json!({ "sessionRef": VibexUseRef::session(&queued_child.id) }),
        )
        .await
        .expect_err("child session with an active execution must not be archived");
    assert_eq!(active_exec_err.code, "session_running");
}

#[tokio::test]
async fn set_session_title_supports_optional_session_ref_with_owned_scope() {
    let fixture = Fixture::new();
    let parent = fixture.session("Bot Home");
    let child = fixture.session("Initial Child Title");
    let foreign = fixture.session("Foreign Session");
    let controlled = fixture.session("Controlled Session");
    fixture.own(&parent, &child);
    {
        let conn = fixture.service.open().unwrap();
        // Simulate a locked Bot Home title: parent itself cannot be auto-renamed,
        // yet renaming an owned child via sessionRef must still succeed.
        SessionRepository::update_title(&conn, &parent.id, "Bot Home Locked").unwrap();
        SessionGrantRepository::grant(
            &conn,
            &parent.id,
            &controlled.id,
            "controlled",
            "human:local",
        )
        .unwrap();
    }
    let actor = fixture.actor(&parent);
    let parent_ref = VibexUseRef::session(&parent.id).as_uri();
    let child_ref = VibexUseRef::session(&child.id).as_uri();

    // Omitting sessionRef targets actor.session_id (backward-compatible) and hits lock.
    let default_target = fixture
        .call(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({ "title": "Should hit parent lock" }),
        )
        .await;
    assert_eq!(default_target["status"], "locked");
    assert_eq!(default_target["sessionRef"], parent_ref);
    assert_eq!(default_target["title"], "Bot Home Locked");

    // Passing null sessionRef also falls back to actor.session_id.
    let null_target = fixture
        .call(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({ "title": "Still parent", "sessionRef": null }),
        )
        .await;
    assert_eq!(null_target["status"], "locked");
    assert_eq!(null_target["sessionRef"], parent_ref);

    // Passing an owned child sessionRef renames the child and returns its sessionRef.
    let child_renamed = fixture
        .call(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({ "title": "Fix Batch 3 MCP tools", "sessionRef": child_ref }),
        )
        .await;
    assert_eq!(child_renamed["status"], "updated");
    assert_eq!(child_renamed["sessionRef"], child_ref);
    assert_eq!(child_renamed["title"], "Fix Batch 3 MCP tools");
    {
        let conn = fixture.service.open().unwrap();
        assert_eq!(
            SessionRepository::get(&conn, &child.id)
                .unwrap()
                .unwrap()
                .title,
            "Fix Batch 3 MCP tools"
        );
        assert_eq!(
            SessionRepository::get(&conn, &parent.id)
                .unwrap()
                .unwrap()
                .title,
            "Bot Home Locked"
        );
    }

    // Passing non-Owned targets is rejected.
    let foreign_err = fixture
        .call_result(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({
                "title": "Unauthorized",
                "sessionRef": VibexUseRef::session(&foreign.id),
            }),
        )
        .await
        .expect_err("foreign sessionRef must be rejected");
    assert_eq!(foreign_err.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);

    let controlled_err = fixture
        .call_result(
            &actor,
            VibexUseTool::SetSessionTitle,
            json!({
                "title": "Out of owned scope",
                "sessionRef": VibexUseRef::session(&controlled.id),
            }),
        )
        .await
        .expect_err("controlled sessionRef outside Owned scope must be rejected");
    assert_eq!(controlled_err.code, use_codes::SCOPE_DENIED);
}

#[tokio::test]
async fn archive_and_unarchive_reject_initializing_and_closed_children() {
    let fixture = Fixture::new();
    let parent = fixture.session("Manager Bot");
    let initializing_child = fixture.session("Initializing Worker");
    let closed_child = fixture.session("Closed Worker");
    fixture.own(&parent, &initializing_child);
    fixture.own(&parent, &closed_child);
    {
        let conn = fixture.service.open().unwrap();
        SessionRepository::update_state(
            &conn,
            &initializing_child.id,
            AgentSessionState::Initializing,
        )
        .unwrap();
        SessionRepository::update_state(&conn, &closed_child.id, AgentSessionState::Closed)
            .unwrap();
    }
    let actor = fixture.actor(&parent);

    let init_err = fixture
        .call_result(
            &actor,
            VibexUseTool::ArchiveSession,
            json!({ "sessionRef": VibexUseRef::session(&initializing_child.id) }),
        )
        .await
        .expect_err("initializing child session must not be archived");
    assert_eq!(init_err.code, "session_running");

    for tool in [VibexUseTool::ArchiveSession, VibexUseTool::UnarchiveSession] {
        let closed_err = fixture
            .call_result(
                &actor,
                tool,
                json!({ "sessionRef": VibexUseRef::session(&closed_child.id) }),
            )
            .await
            .expect_err("closed child session must not be archived or unarchived");
        assert_eq!(closed_err.code, "session_closed");
    }

    let conn = fixture.service.open().unwrap();
    assert_eq!(
        SessionRepository::get(&conn, &closed_child.id)
            .unwrap()
            .unwrap()
            .state,
        AgentSessionState::Closed
    );
}

#[tokio::test]
async fn blocking_ui_surface_cancel_falls_back_and_live_waiter_does_not_duplicate() {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use vibex_core::{
        AcpAdapterId, AgentSessionRuntimeSelectionState, BindingState, NativeStateHomeId,
        ProviderKind, ProviderProfileId, RuntimeBinding, RuntimeBindingId,
        SessionRuntimeConfigState, SessionRuntimeSelectionStatus,
        SetDesiredAgentSessionRuntimeRequest, SubmitUiSurfaceRequest,
        SwitchAgentSessionRuntimeResponse, TransportKind, UserMessagePayload,
    };
    use vibex_db::UiSurfaceRepository;

    struct StaticSelection {
        selection: SessionRuntimeSelection,
        binding_id: RuntimeBindingId,
    }

    #[async_trait]
    impl vibex_agent::MessageRuntimeSelection for StaticSelection {
        fn get_selection_state(
            &self,
            _session_id: &VibexSessionId,
        ) -> VibexResult<AgentSessionRuntimeSelectionState> {
            Ok(AgentSessionRuntimeSelectionState {
                desired: self.selection.clone(),
                effective: self.selection.clone(),
                status: SessionRuntimeSelectionStatus::Ready,
                session_revision: 0,
                selection_revision: 0,
                current_binding_id: Some(self.binding_id.clone()),
                activation_generation: 0,
                pending_switch_id: None,
                actionable_error: None,
            })
        }

        async fn resolve_desired_runtime(
            &self,
            _session_id: &VibexSessionId,
            desired: &SessionRuntimeSelection,
        ) -> VibexResult<SessionRuntimeSelection> {
            Ok(desired.clone())
        }

        async fn set_desired_runtime(
            &self,
            _request: SetDesiredAgentSessionRuntimeRequest,
        ) -> VibexResult<AgentSessionRuntimeSelectionState> {
            unreachable!("runtime already ready")
        }

        async fn force_fresh_runtime(
            &self,
            _session_id: &VibexSessionId,
            _idempotency_key: String,
            _target: SessionRuntimeSelection,
        ) -> VibexResult<SwitchAgentSessionRuntimeResponse> {
            unreachable!("runtime already ready")
        }

        async fn initialize_session_runtime(
            &self,
            _session_id: &VibexSessionId,
            _desired: SessionRuntimeSelection,
        ) -> VibexResult<()> {
            Ok(())
        }
    }

    struct CapturingDispatcher {
        db_path: std::path::PathBuf,
        dispatched: Arc<Mutex<Vec<SendAgentMessageRequest>>>,
        notify: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl vibex_agent::MessageDispatchExecutor for CapturingDispatcher {
        async fn dispatch_message(
            &self,
            _submission_id: MessageSubmissionId,
            request: SendAgentMessageRequest,
        ) -> VibexResult<Vec<TimelineItem>> {
            let mut conn = open_database(&self.db_path)?;
            let user = TimelineRepository::append(
                &mut conn,
                &request.session_id,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: request.text.clone(),
                    attachments: request.attachments.clone(),
                    mentions: request.mentions.clone(),
                    delivery: request.delivery,
                    provenance: request.provenance.clone(),
                }),
                request.correlation_id.as_ref(),
                None,
                TimelineRedactionState::None,
            )?;
            self.dispatched.lock().unwrap().push(request);
            self.notify.notify_waiters();
            Ok(vec![user])
        }
    }

    let fixture = Fixture::new();
    let session = fixture.session("Bot Confirmation Session");
    let actor = fixture.actor(&session);
    let db_path = fixture.directory.path().join("runtime.db");

    let provider_profile_id =
        ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string()).unwrap();
    let selection = SessionRuntimeSelection::provider(
        session.agent_id.clone(),
        provider_profile_id,
        "fixture-model",
    );
    let mut runtime_config = SessionRuntimeConfigState {
        preferred_model: selection.model_id().map(str::to_string),
        effective_model: selection.model_id().map(str::to_string),
        ..SessionRuntimeConfigState::default()
    };
    runtime_config.mark_generation_if_converged(0);
    let now = unix_timestamp_ms();
    let binding = RuntimeBinding {
        binding_id: RuntimeBindingId::new(),
        session_id: session.id.clone(),
        agent_id: session.agent_id.clone(),
        transport_kind: TransportKind::Acp,
        auth_source: selection.auth_source.clone(),
        auth_source_revision: 1,
        adapter_id: AcpAdapterId::parse("codex-acp").unwrap(),
        adapter_version: "1.0.0".to_string(),
        adapter_compatibility_identity: "codex-acp@1".to_string(),
        native_session_id: Some("native-ui-surface-test".to_string()),
        native_state_home_id: NativeStateHomeId::new(),
        provider_resume_identity: None,
        process_spawn_fingerprint: "ui-surface-integration-test".to_string(),
        session_runtime_config_state: runtime_config,
        capability_snapshot: None,
        restore_compatibility_key: None,
        last_context_sequence: 0,
        last_summary_sequence: 0,
        context_bridge_version: 0,
        activation_generation: 0,
        binding_state: BindingState::Current,
        created_by_switch_id: None,
        created_at_ms: now,
        updated_at_ms: now,
    };
    {
        let mut conn = fixture.service.open().unwrap();
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
    }

    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let dispatcher: Arc<dyn vibex_agent::MessageDispatchExecutor> = Arc::new(CapturingDispatcher {
        db_path: db_path.clone(),
        dispatched: dispatched.clone(),
        notify: notify.clone(),
    });
    let coordinator = Arc::new(
        vibex_agent::MessageSubmissionCoordinator::new(
            &db_path,
            Arc::new(StaticSelection {
                selection,
                binding_id: binding.binding_id,
            }),
            Arc::downgrade(&dispatcher),
            vibex_agent::MessageSubmissionCoordinatorConfig {
                poll_interval: Duration::from_millis(5),
                fallback_poll_interval: Duration::from_millis(5),
            },
        )
        .unwrap(),
    );
    fixture
        .service
        .manager
        .install_message_submission_coordinator(&coordinator)
        .unwrap();

    let spec = json!({
        "version": 1,
        "root": {
            "id": "root",
            "type": "stack",
            "children": [
                { "id": "f1", "type": "text_input", "state_key": "env", "label": "Env", "required": true },
                { "id": "f2", "type": "text_input", "state_key": "region", "label": "Region", "required": true },
                { "id": "f3", "type": "text_input", "state_key": "tier", "label": "Tier", "required": true },
                { "id": "f4", "type": "text_input", "state_key": "owner", "label": "Owner", "required": true },
                { "id": "go", "type": "button", "action_id": "approve", "label": "Approve", "kind": "primary", "submit": true }
            ]
        }
    });

    // 1. Simulate MCP client cancelling a blocking `vibex_render_ui` call early.
    let cancel_service = fixture.service.clone();
    let cancel_actor = actor.clone();
    let cancel_spec = spec.clone();
    let cancel_call = tokio::spawn(async move {
        cancel_service
            .call(
                cancel_actor,
                VibexUseTool::RenderUi,
                json!({
                    "title": "Confirm Rollout",
                    "interaction": "blocking",
                    "timeoutMs": 60_000,
                    "spec": cancel_spec,
                }),
            )
            .await
    });

    let wait_deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    let cancelled_surface = loop {
        let waiting = {
            let conn = fixture.service.open().unwrap();
            UiSurfaceRepository::list_waiting_surfaces(&conn, &session.id).unwrap()
        };
        if let Some(surface) = waiting.into_iter().next() {
            break surface;
        }
        assert!(
            tokio::time::Instant::now() < wait_deadline,
            "timed out waiting for blocking UI surface to persist"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    cancel_call.abort();
    let join_err = cancel_call
        .await
        .expect_err("aborted blocking render_ui task should cancel");
    assert!(join_err.is_cancelled());

    let mut values = BTreeMap::new();
    values.insert("env".to_string(), json!("prod"));
    values.insert("region".to_string(), json!("eu-west-1"));
    values.insert("tier".to_string(), json!("gold"));
    values.insert("owner".to_string(), json!("release-team"));

    fixture
        .service
        .manager
        .submit_ui_surface(SubmitUiSurfaceRequest {
            session_id: session.id.clone(),
            surface_id: cancelled_surface.id.clone(),
            revision: cancelled_surface.revision,
            action_id: Some("approve".to_string()),
            label: Some("Approve".to_string()),
            values: values.clone(),
            actor_device_id: None,
        })
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    loop {
        if !dispatched.lock().unwrap().is_empty() {
            break;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "expected fallback background submission"
        );
        let _ = tokio::time::timeout(remaining, notify.notified()).await;
    }
    {
        let messages = dispatched.lock().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].provenance, MessageProvenance::HumanInput);
        let values_line = messages[0]
            .text
            .lines()
            .find_map(|line| line.strip_prefix("values: "))
            .expect("fallback message should carry full values JSON");
        let parsed: BTreeMap<String, Value> = serde_json::from_str(values_line).unwrap();
        assert_eq!(parsed, values);
    }

    // 2. When the blocking `vibex_render_ui` waiter stays alive, submitting delivers
    //    directly to the tool call without enqueuing a duplicate background message.
    let service = fixture.service.clone();
    let live_actor = actor.clone();
    let live_spec = spec.clone();
    let live_call = tokio::spawn(async move {
        service
            .call(
                live_actor,
                VibexUseTool::RenderUi,
                json!({
                    "title": "Live Confirmation",
                    "interaction": "blocking",
                    "timeoutMs": 60_000,
                    "spec": live_spec,
                }),
            )
            .await
            .unwrap()
    });

    let live_deadline = tokio::time::Instant::now() + TEST_TIMEOUT;
    let live_surface = loop {
        let waiting = {
            let conn = fixture.service.open().unwrap();
            UiSurfaceRepository::list_waiting_surfaces(&conn, &session.id).unwrap()
        };
        if let Some(surface) = waiting.into_iter().next() {
            break surface;
        }
        assert!(
            tokio::time::Instant::now() < live_deadline,
            "timed out waiting for live blocking UI surface to persist"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    fixture
        .service
        .manager
        .submit_ui_surface(SubmitUiSurfaceRequest {
            session_id: session.id.clone(),
            surface_id: live_surface.id.clone(),
            revision: live_surface.revision,
            action_id: Some("approve".to_string()),
            label: Some("Approve".to_string()),
            values: values.clone(),
            actor_device_id: None,
        })
        .await
        .unwrap();

    let tool_result = tokio::time::timeout(TEST_TIMEOUT, live_call)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tool_result["status"], "submitted");
    assert_eq!(
        tool_result["values"],
        serde_json::to_value(&values).unwrap()
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        dispatched.lock().unwrap().len(),
        1,
        "live blocking waiter must not enqueue a second background message"
    );
}
