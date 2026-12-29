use super::*;
use crate::sidebar_organization::{SessionGroupPresentationRequest, SidebarOrganizationBridge};
use vibex_config_switch::ProviderConfigService;
use vibex_core::{
    AgentSessionSafety, ElicitationRequest, ElicitationRequestStatus, RequestId, WorkspaceMode,
};

struct Fixture {
    service: Arc<VibexUseService>,
    directory: tempfile::TempDir,
}

#[test]
fn selected_delegation_mentions_preserve_explicit_ranges_and_exact_runtime() {
    let mut request = HumanDelegationRequest::new(VibexSessionId::new(), "Review the context");
    let selected = VibexSessionId::new();
    let another = VibexSessionId::new();
    let runtime = VibexUseRef::runtime_option("selected_option");
    request.context_refs.push(TeamContextReference {
        session_id: selected.clone(),
        from_sequence: Some(3),
        through_sequence: Some(7),
    });
    request.mentions = vec![
        vibex_core::VibexUseMention::session(&selected, None),
        vibex_core::VibexUseMention::session(&another, None),
        vibex_core::VibexUseMention::agent(&AgentId::parse("codex").unwrap(), &runtime, None),
    ];
    selected_delegation_context(&mut request).unwrap();
    assert_eq!(request.runtime_option_ref.as_ref(), Some(&runtime));
    assert_eq!(request.context_refs.len(), 2);
    assert_eq!(request.context_refs[0].from_sequence, Some(3));
    assert_eq!(request.context_refs[0].through_sequence, Some(7));
    assert_eq!(request.context_refs[1].session_id, another);
    assert_eq!(request.context_refs[1].from_sequence, None);
    selected_delegation_context(&mut request).unwrap();
    assert_eq!(request.context_refs.len(), 2);
}

/// The delegation target carries the reader's tuning beside the option.
///
/// A catalogue option is an Agent, a source and a model. Depth, mode and
/// feature values are how that option runs, so they travel in `target` and the
/// resolver validates them against what the option advertises. Sending them as
/// part of the reference would force the catalogue to publish one entry per
/// combination.
#[test]
fn a_delegation_target_carries_the_depth_mode_and_features_beside_the_option() {
    let mut request = HumanDelegationRequest::new(VibexSessionId::new(), "Tune the target");
    let reference = VibexUseRef::runtime_option("option_abc");
    request.runtime_option_ref = Some(reference.clone());
    request.reasoning_effort = Some("high".to_string());
    request.mode_id = Some("build".to_string());
    request
        .config_values
        .insert("auto_approve".to_string(), "true".to_string());

    let target = delegation_target_arguments(&request).unwrap();
    assert_eq!(
        target.get("selectionRef").and_then(|value| value.as_str()),
        Some(reference.as_uri().as_str())
    );
    assert_eq!(
        target
            .get("reasoningEffort")
            .and_then(|value| value.as_str()),
        Some("high")
    );
    assert_eq!(
        target.get("modeId").and_then(|value| value.as_str()),
        Some("build")
    );
    assert_eq!(
        target
            .get("configValues")
            .and_then(|value| value.get("auto_approve"))
            .and_then(|value| value.as_str()),
        Some("true")
    );

    // An untuned delegation stays a bare reference, so an older client's
    // payload is byte-for-byte what it always was.
    let mut bare = HumanDelegationRequest::new(VibexSessionId::new(), "Bare target");
    bare.runtime_option_ref = Some(reference.clone());
    let target = delegation_target_arguments(&bare).unwrap();
    assert_eq!(target.as_object().map(serde_json::Map::len), Some(1));
    assert_eq!(
        target.get("selectionRef").and_then(|value| value.as_str()),
        Some(reference.as_uri().as_str())
    );
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("team.db");
        let manager = Arc::new(AgentManager::new(&path).unwrap());
        let catalog = Arc::new(RuntimeOptionCatalogService::new(
            manager.clone(),
            ProviderConfigService::new(&path),
        ));
        let service = VibexUseService::new(
            &path,
            "team-test",
            manager,
            catalog,
            SessionGroupPresentationBridge::new(),
            SidebarOrganizationBridge::new(),
            1,
        );
        Self { service, directory }
    }

    fn session(&self, title: &str) -> AgentSession {
        let conn = self.service.open().unwrap();
        let (project, workspace) = WorkspaceRepository::ensure(
            &conn,
            self.directory.path(),
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let now = unix_timestamp_ms();
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: project.id,
            workspace_id: workspace.id,
            workspace_root: workspace.root_path,
            workspace_mode: WorkspaceMode::CurrentCheckout,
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

    /// The task a parent handed to the child, in the phase the child runs in.
    fn running_task(&self, parent: &AgentSession, child: &AgentSession) -> AgentDelegation {
        let mut conn = self.service.open().unwrap();
        let mut task = AgentDelegation::single_turn_legacy(
            parent.id.clone(),
            "running-task",
            "Review changes",
            "Check the behavior and report the result",
            Some(parent.agent_id.clone()),
            AgentDelegationStatus::Running,
            unix_timestamp_ms(),
        );
        task.child_session_id = Some(child.id.clone());
        task.root_session_id = Some(parent.id.clone());
        match AgentDelegationRepository::reserve_or_get(&mut conn, &task, 8).unwrap() {
            vibex_db::AgentDelegationReservation::Claimed(task) => task,
            other => panic!("expected a new task, got {other:?}"),
        }
    }

    fn user_group(&self, owner: &AgentSession) -> GroupPresentationRecord {
        let id = SessionGroupId::new();
        let members = vec![owner.id.clone()];
        let layout = SessionGroupLayoutIntent::default();
        GroupPresentationRepository::reserve_or_get(
            &self.service.open().unwrap(),
            None,
            owner.id.as_str(),
            id.as_str(),
            &SessionGroupScope::Workspace {
                workspace_ref: VibexUseRef::workspace(owner.workspace_id.as_str()),
            },
            "Review",
            &members,
            &layout,
            "recoverable-human-group",
        )
        .unwrap();
        self.service
            .sync_user_group(id.as_str(), "My review", &members, &layout, 17)
            .unwrap();
        GroupPresentationRepository::get(&self.service.open().unwrap(), id.as_str())
            .unwrap()
            .unwrap()
    }

    fn reopened_service(&self) -> Arc<VibexUseService> {
        VibexUseService::new(
            &self.service.db_path,
            self.service.authority.clone(),
            self.service.manager.clone(),
            self.service.runtime_catalog.clone(),
            SessionGroupPresentationBridge::new(),
            SidebarOrganizationBridge::new(),
            self.service.activation_revision(),
        )
    }

    async fn interrupted_presentation(
        &self,
        request: TeamPresentationRequest,
    ) -> VibexUseOperation {
        let mut shell = self.service.presentation.attach();
        let service = self.service.clone();
        let call = tokio::spawn(async move {
            service
                .human_present_team(request, "interrupted-show".into(), "human:local".into())
                .await
        });
        let pending = tokio::time::timeout(std::time::Duration::from_secs(5), shell.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            pending,
            SessionGroupPresentationRequest::Apply { .. }
        ));
        // Kill the caller after acceptance and before the display reply. The
        // new service below must resume from SQLite, without an in-memory gate.
        call.abort();
        assert!(call.await.unwrap_err().is_cancelled());
        drop(pending);
        self.service.presentation.detach();
        VibexUseOperationRepository::list_pending(&self.service.open().unwrap())
            .unwrap()
            .into_iter()
            .find(|operation| operation.tool == "human_present_team")
            .unwrap()
    }
}

#[tokio::test]
async fn human_access_retry_does_not_undo_a_newer_revoke() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let target = fixture.session("Context");
    let request = SessionAccessRequest {
        grantee_session_id: parent.id.clone(),
        target_session_id: target.id.clone(),
        access: SessionAccess::Control,
    };
    let first = fixture
        .service
        .human_set_session_access(request.clone(), "control".into(), "human:local".into())
        .await
        .unwrap();
    assert!(first.changed);
    fixture
        .service
        .human_set_session_access(
            SessionAccessRequest {
                access: SessionAccess::Revoke,
                ..request.clone()
            },
            "revoke".into(),
            "human:local".into(),
        )
        .await
        .unwrap();
    let replay = fixture
        .service
        .human_set_session_access(request.clone(), "control".into(), "human:local".into())
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert!(
        SessionGrantRepository::get(&fixture.service.open().unwrap(), &parent.id, &target.id)
            .unwrap()
            .is_none()
    );
    let conflict = fixture
        .service
        .human_set_session_access(
            SessionAccessRequest {
                access: SessionAccess::Read,
                ..request
            },
            "control".into(),
            "human:local".into(),
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code, use_codes::IDEMPOTENCY_PAYLOAD_CONFLICT);
}

#[tokio::test]
async fn human_tree_pages_keep_ownership_and_direct_navigation_ancestors() {
    let fixture = Fixture::new();
    let roots: Vec<_> = (0..4)
        .map(|index| fixture.session(&format!("Root {index}")))
        .collect();
    let children: Vec<_> = (0..3)
        .map(|index| fixture.session(&format!("Worker {index}")))
        .collect();
    for child in &children {
        fixture.own(&roots[0], child);
    }
    let grandchild = fixture.session("Nested worker");
    fixture.own(&children[0], &grandchild);
    let mut request = SessionTreeRequest {
        limit: Some(2),
        ..Default::default()
    };
    let mut loaded = std::collections::BTreeSet::new();
    loop {
        let page = fixture
            .service
            .human_session_tree(request.clone())
            .await
            .unwrap();
        assert!(page.ancestors.is_empty());
        assert!(page.nodes.len() <= 2);
        for node in page.nodes {
            assert!(node.parent_session_ref.is_none());
            assert!(loaded.insert(node.session_ref.session_id().unwrap()));
        }
        if !page.has_more {
            break;
        }
        request.cursor = page.next_cursor;
    }
    assert_eq!(
        loaded,
        roots.iter().map(|session| session.id.clone()).collect()
    );
    request = SessionTreeRequest {
        parent_session_id: Some(roots[0].id.clone()),
        limit: Some(2),
        ..Default::default()
    };
    loaded.clear();
    loop {
        let page = fixture
            .service
            .human_session_tree(request.clone())
            .await
            .unwrap();
        assert_eq!(page.ancestors.len(), 1);
        assert_eq!(
            page.ancestors[0].session_ref.session_id().as_ref(),
            Some(&roots[0].id)
        );
        for node in page.nodes {
            assert_eq!(
                node.parent_session_ref
                    .as_ref()
                    .and_then(VibexUseRef::session_id)
                    .as_ref(),
                Some(&roots[0].id)
            );
            assert!(loaded.insert(node.session_ref.session_id().unwrap()));
        }
        if !page.has_more {
            break;
        }
        request.cursor = page.next_cursor;
    }
    assert_eq!(
        loaded,
        children.iter().map(|session| session.id.clone()).collect()
    );
    let direct = fixture
        .service
        .human_session_tree(SessionTreeRequest {
            parent_session_id: Some(grandchild.id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(direct.nodes.is_empty());
    assert_eq!(
        direct
            .ancestors
            .iter()
            .filter_map(|node| node.session_ref.session_id())
            .collect::<Vec<_>>(),
        vec![
            roots[0].id.clone(),
            children[0].id.clone(),
            grandchild.id.clone()
        ]
    );
    assert_eq!(direct.registry.len(), 3);
}

/// The counts under a row describe the branch the row is hiding.
///
/// The session itself is not one of its descendants: a leaf that counted its
/// own running task or its own pending request painted "1 running" or "1
/// waiting" beside a session that owns nothing, which reads as a sub-session
/// nobody can open. The row already reports its own state, and the counts
/// belong to whoever owns the session, so the parent keeps reporting them.
#[tokio::test]
async fn branch_counts_name_descendants_and_never_the_session_itself() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let child = fixture.session("Worker");
    fixture.own(&parent, &child);
    let task = fixture.running_task(&parent, &child);
    assert_eq!(task.phase(), DelegationTaskPhase::Active);
    ElicitationRepository::insert_request(
        &fixture.service.open().unwrap(),
        &ElicitationRequest {
            id: RequestId::new(),
            session_id: child.id.clone(),
            provider_request_id: None,
            tool_call_id: None,
            message: "Which target?".to_string(),
            title: Some("Target".to_string()),
            description: None,
            fields: Vec::new(),
            status: ElicitationRequestStatus::Pending,
            requested_at_ms: unix_timestamp_ms(),
        },
    )
    .unwrap();

    // The child is running and parked on the question, and both are its own
    // state: it hides no branch, so it counts no descendants.
    let leaf = fixture
        .service
        .session_tree_node(&child.id)
        .unwrap()
        .expect("the child should have a node");
    assert_eq!(leaf.child_count, 0);
    assert_eq!(leaf.active_descendants, 0);
    assert_eq!(leaf.blocked_descendants, 0);
    assert!(matches!(
        leaf.blocked_on,
        Some(DelegationBlockedOn::Question { .. })
    ));

    // The parent still counts both, so a folded branch keeps saying that
    // someone inside it is running and someone needs the reader.
    let root = fixture
        .service
        .session_tree_node(&parent.id)
        .unwrap()
        .expect("the parent should have a node");
    assert_eq!(root.child_count, 1);
    assert_eq!(root.active_descendants, 1);
    assert_eq!(root.blocked_descendants, 1);
}

#[test]
fn referenceable_sessions_match_owned_and_older_sessions_before_limiting() {
    let fixture = Fixture::new();
    let parent = fixture.session("Recent conversation");
    let child = fixture.session("Earlier 100% report");
    fixture.own(&parent, &child);
    let conn = fixture.service.open().unwrap();
    conn.execute(
        "UPDATE agent_sessions SET updated_at_ms = 1, current_agent_id = 'review-helper'
         WHERE session_id = ?1",
        params![child.id.as_str()],
    )
    .unwrap();
    for query in ["  EARLIER  ", "100%", "HELPER", child.id.as_str()] {
        let matches = fixture.service.referenceable_sessions(query, 1).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, child.id);
    }
    assert_eq!(
        fixture.service.referenceable_sessions("", 1).unwrap()[0].id,
        parent.id
    );
    assert!(
        fixture
            .service
            .referenceable_sessions("", 0)
            .unwrap()
            .is_empty()
    );
    conn.execute(
        "UPDATE agent_sessions SET archived_at_ms = 1 WHERE session_id = ?1",
        params![child.id.as_str()],
    )
    .unwrap();
    assert!(
        fixture
            .service
            .referenceable_sessions("earlier", 1)
            .unwrap()
            .is_empty()
    );
    conn.execute(
        "UPDATE agent_sessions SET deleted_at_ms = 1 WHERE session_id = ?1",
        params![parent.id.as_str()],
    )
    .unwrap();
    assert!(
        fixture
            .service
            .referenceable_sessions("", 10)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn human_interrupt_rejects_a_stale_task_revision_and_changed_controller() {
    let fixture = Fixture::new();
    let parent = fixture.session("Lead");
    let child = fixture.session("Worker");
    fixture.own(&parent, &child);
    let mut conn = fixture.service.open().unwrap();
    let mut task = AgentDelegation::single_turn_legacy(
        parent.id.clone(),
        "interrupt-task",
        "Review",
        "Review this change",
        Some(child.agent_id.clone()),
        AgentDelegationStatus::Starting,
        unix_timestamp_ms(),
    );
    task.root_session_id = Some(parent.id.clone());
    task.child_session_id = Some(child.id.clone());
    task.completion_policy = DelegationCompletionPolicy::OwnerReview;
    let task = match AgentDelegationRepository::reserve_or_get(&mut conn, &task, 8).unwrap() {
        vibex_db::AgentDelegationReservation::Claimed(task) => task,
        other => panic!("expected a task, got {other:?}"),
    };
    SessionControllerRepository::claim(&conn, &child.id, &task.id, &parent.id, None).unwrap();
    let mut request = TeamTaskControlRequest {
        session_id: parent.id,
        task_id: task.id.clone(),
        expected_revision: Some(0),
        action: TeamTaskAction::Interrupt,
    };
    assert_eq!(
        fixture
            .service
            .human_control_team_task(
                request.clone(),
                "stale-interrupt".into(),
                "human:local".into(),
            )
            .await
            .unwrap_err()
            .code,
        use_codes::REVISION_CONFLICT
    );
    request.expected_revision = Some(task.revision);
    SessionControllerRepository::mark_human_controlled(&conn, &child.id).unwrap();
    assert_eq!(
        fixture
            .service
            .human_control_team_task(request, "changed-controller".into(), "human:local".into(),)
            .await
            .unwrap_err()
            .code,
        use_codes::CONTROLLER_CHANGED
    );
    let unchanged = AgentDelegationRepository::get(&conn, &task.id)
        .unwrap()
        .unwrap();
    assert_eq!(unchanged.revision, task.revision);
    assert_eq!(unchanged.phase(), task.phase());
}

#[tokio::test]
async fn taskless_interrupt_checks_the_first_queued_round_and_replays_acceptance() {
    let fixture = Fixture::new();
    let session = fixture.session("Standalone session");
    let mut conn = fixture.service.open().unwrap();
    let actor = fixture.service.human_actor(&conn, &session.id).unwrap();
    let mut executions = Vec::new();
    for key in ["first-round", "second-round"] {
        let arguments = serde_json::json!({
            "sessionRef": VibexUseRef::session(&session.id).as_uri(),
            "idempotencyKey": key,
            "text": "Review the next round",
        });
        let (operation, claimed) = fixture
            .service
            .reserve_operation(
                &conn,
                &actor,
                VibexUseTool::SendMessage,
                key,
                &arguments_fingerprint(&arguments),
                &arguments,
            )
            .unwrap();
        assert!(claimed);
        let submission = vibex_db::MessageSubmissionRepository::enqueue(
            &mut conn,
            MessageSubmissionId::new(),
            &SendAgentMessageRequest {
                session_id: session.id.clone(),
                message_idempotency_key: key.into(),
                desired_runtime: SessionRuntimeSelection::provider(
                    session.agent_id.clone(),
                    vibex_core::ProviderProfileId::parse("provider_fixture").unwrap(),
                    "fixture-model",
                ),
                text: "Review the next round".into(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: MessageProvenance::DelegatedInput {
                    actor_session_ref: VibexUseRef::session(&session.id),
                    task_ref: None,
                    operation_ref: operation.operation_ref,
                    actor_bot_id: None,
                    actor_bot_name: None,
                },
            },
        )
        .unwrap();
        let execution =
            VibexUseExecutionRepository::get_by_submission(&conn, &submission.submission_id)
                .unwrap()
                .unwrap();
        VibexUseOperationRepository::update_state(
            &conn,
            &operation.id,
            VibexUseOperationState::Succeeded,
            None,
            None,
            false,
        )
        .unwrap();
        assert!(execution.task_ref.is_none());
        executions.push(execution);
    }
    let stale = serde_json::json!({
        "sessionRef": VibexUseRef::session(&session.id).as_uri(),
        "expectedExecutionRef": executions[1].execution_ref.as_uri(),
        "idempotencyKey": "wrong-round",
    });
    assert_eq!(
        fixture
            .service
            .interrupt(&actor, &stale)
            .await
            .unwrap_err()
            .code,
        use_codes::CONTROLLER_CHANGED
    );
    let current = serde_json::json!({
        "sessionRef": VibexUseRef::session(&session.id).as_uri(),
        "expectedExecutionRef": executions[0].execution_ref.as_uri(),
        "idempotencyKey": "current-round",
    });
    // Another accepted interrupt loses its caller after the durable target
    // checkpoint. Recovery must retain that target after a successor exists.
    let mut recovery_request = current.clone();
    recovery_request["idempotencyKey"] = serde_json::json!("recover-current-round");
    let (pending, claimed) = fixture
        .service
        .reserve_operation(
            &conn,
            &actor,
            VibexUseTool::Interrupt,
            "recover-current-round",
            &arguments_fingerprint(&recovery_request),
            &recovery_request,
        )
        .unwrap();
    assert!(claimed);
    assert!(vibex_db::VibexUseInterruptRepository::request(&conn, &executions[0].id).unwrap());
    VibexUseOperationRepository::set_checkpoint_once(
        &conn,
        &pending.id,
        "interrupt_execution_id",
        executions[0].id.as_str(),
    )
    .unwrap();
    fixture
        .service
        .record_operation_resource(
            &conn,
            &pending,
            "execution",
            executions[0].execution_ref.clone(),
        )
        .unwrap();
    let accepted = fixture.service.interrupt(&actor, &current).await.unwrap();
    assert_eq!(accepted["status"], "accepted");
    for (index, execution) in executions.iter().enumerate() {
        let submission =
            vibex_db::MessageSubmissionRepository::get(&conn, &execution.submission_id)
                .unwrap()
                .unwrap();
        assert_eq!(
            submission.status,
            if index == 0 {
                vibex_core::MessageSubmissionStatus::Cancelled
            } else {
                vibex_core::MessageSubmissionStatus::AwaitingRuntime
            }
        );
        assert!(submission.dispatched_at_ms.is_none());
        assert_eq!(
            vibex_db::VibexUseInterruptRepository::is_requested(&conn, &execution.id).unwrap(),
            index == 0
        );
    }
    // The accepted retry still succeeds after its expected round was cancelled.
    fixture.service.interrupt(&actor, &current).await.unwrap();
    assert_eq!(
        fixture
            .reopened_service()
            .recover_operations()
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        VibexUseOperationRepository::get(&conn, &pending.id)
            .unwrap()
            .unwrap()
            .state,
        VibexUseOperationState::Succeeded
    );
    assert_eq!(
        vibex_db::VibexUseInterruptRepository::current_execution(&conn, &session.id)
            .unwrap()
            .unwrap()
            .id,
        executions[1].id
    );
    assert!(!vibex_db::VibexUseInterruptRepository::request(&conn, &executions[0].id).unwrap());
    // A submission can finish before its observer updates the execution row.
    // Such a round must not acquire a late interrupt marker either.
    use vibex_core::MessageSubmissionStatus;
    for statuses in [
        MessageSubmissionStatus::AwaitingRuntime,
        MessageSubmissionStatus::ReadyToDispatch,
        MessageSubmissionStatus::AboutToPrompt,
        MessageSubmissionStatus::Dispatched,
        MessageSubmissionStatus::Completed,
    ]
    .windows(2)
    {
        vibex_db::MessageSubmissionRepository::advance_status(
            &conn,
            &executions[1].submission_id,
            statuses[0],
            statuses[1],
        )
        .unwrap();
    }
    assert!(!vibex_db::VibexUseInterruptRepository::request(&conn, &executions[1].id).unwrap());
    assert!(
        !vibex_db::VibexUseInterruptRepository::is_requested(&conn, &executions[1].id).unwrap()
    );
}

#[tokio::test]
async fn human_ack_is_team_scoped_atomic_and_independent_from_agent_delivery() {
    let fixture = Fixture::new();
    let root = fixture.session("Root");
    let foreign = fixture.session("Other team");
    let conn = fixture.service.open().unwrap();
    for (id, session) in [("ours", &root), ("foreign", &foreign)] {
        VibexUseEventRepository::append(
            &conn,
            id,
            Some(&session.id),
            DelegationTaskEventKind::TaskResultAvailable,
            None,
            Some(&session.id),
            1,
            &serde_json::json!({}),
        )
        .unwrap();
    }
    let before = fixture
        .service
        .human_team_snapshot(TeamSnapshotRequest::new(root.id.clone()))
        .await
        .unwrap();
    assert_eq!(before.inbox.events.len(), 1);
    assert!(!before.inbox.events[0].acknowledged);
    let rejected = fixture
        .service
        .human_acknowledge_team_events(
            TeamAcknowledgeRequest {
                session_id: root.id.clone(),
                event_ids: vec!["ours".into(), "foreign".into()],
            },
            "human:local".into(),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "team_event_scope_denied");
    assert_eq!(
        VibexUseEventRepository::unacknowledged_for_root(
            &conn,
            HUMAN_INBOX,
            &root.id,
            0,
            10,
            false
        )
        .unwrap()
        .len(),
        1
    );
    let request = TeamAcknowledgeRequest {
        session_id: root.id.clone(),
        event_ids: vec!["ours".into()],
    };
    assert_eq!(
        fixture
            .service
            .human_acknowledge_team_events(request.clone(), "human:local".into())
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        fixture
            .service
            .human_acknowledge_team_events(request, "human:local".into())
            .await
            .unwrap(),
        0
    );
    let after = fixture
        .service
        .human_team_snapshot(TeamSnapshotRequest::new(root.id.clone()))
        .await
        .unwrap();
    assert!(after.inbox.events.is_empty());
    assert_eq!(
        VibexUseEventRepository::unacknowledged_for_root(
            &conn,
            "agent:root",
            &root.id,
            0,
            10,
            false
        )
        .unwrap()
        .len(),
        1
    );
}

#[test]
fn delegation_reference_replay_cannot_restore_a_revoked_read_grant() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent");
    let target = fixture.session("Context");
    let mut request = HumanDelegationRequest::new(parent.id.clone(), "Review selected context");
    request.context_refs.push(TeamContextReference {
        session_id: target.id.clone(),
        from_sequence: Some(1),
        through_sequence: Some(2),
    });
    fixture
        .service
        .selected_team_references(&request, "delegate", "human:local")
        .unwrap();
    let conn = fixture.service.open().unwrap();
    assert_eq!(
        SessionGrantRepository::get(&conn, &parent.id, &target.id)
            .unwrap()
            .unwrap()
            .scope,
        "referenced"
    );
    SessionGrantRepository::revoke(&conn, &parent.id, &target.id).unwrap();
    fixture
        .service
        .selected_team_references(&request, "delegate", "human:local")
        .unwrap();
    assert!(
        SessionGrantRepository::get(&conn, &parent.id, &target.id)
            .unwrap()
            .is_none()
    );
    request.task = "Different work".into();
    assert_eq!(
        fixture
            .service
            .selected_team_references(&request, "delegate", "human:local")
            .unwrap_err()
            .code,
        use_codes::IDEMPOTENCY_PAYLOAD_CONFLICT
    );
}

#[tokio::test]
async fn human_presentation_resolves_the_group_owner_and_respects_manual_layout_revision() {
    let fixture = Fixture::new();
    let parent = fixture.session("Lead");
    let child = fixture.session("Worker");
    let foreign = fixture.session("Other team");
    fixture.own(&parent, &child);
    let group_id = SessionGroupId::new();
    let members = vec![parent.id.clone(), child.id.clone()];
    let layout = SessionGroupLayoutIntent::default();
    GroupPresentationRepository::reserve_or_get(
        &fixture.service.open().unwrap(),
        None,
        parent.id.as_str(),
        group_id.as_str(),
        &SessionGroupScope::Workspace {
            workspace_ref: VibexUseRef::workspace(parent.workspace_id.as_str()),
        },
        "Review",
        &members,
        &layout,
        "human-group",
    )
    .unwrap();
    fixture
        .service
        .sync_user_group(group_id.as_str(), "My review", &members, &layout, 17)
        .unwrap();
    let record =
        GroupPresentationRepository::get(&fixture.service.open().unwrap(), group_id.as_str())
            .unwrap()
            .unwrap();
    assert!(!record.created_by_caller);
    let request = TeamPresentationRequest {
        session_id: child.id.clone(),
        group_ref: VibexUseRef::group(group_id.as_str()),
        expected_revision: Some(record.revision),
        activation_policy: PresentationActivationPolicy::WhenUserReturns,
        focus_session_id: Some(child.id.clone()),
    };
    let outcome = fixture
        .service
        .human_present_team(request.clone(), "show".into(), "human:local".into())
        .await
        .unwrap();
    assert_eq!(outcome.state, PresentationState::Prepared);
    assert_eq!(
        fixture
            .service
            .human_present_team(request.clone(), "show".into(), "human:local".into())
            .await
            .unwrap(),
        outcome
    );
    let still_user_owned =
        GroupPresentationRepository::get(&fixture.service.open().unwrap(), group_id.as_str())
            .unwrap()
            .unwrap();
    assert!(!still_user_owned.created_by_caller);
    assert_eq!(still_user_owned.revision, record.revision);
    let mut stale = request.clone();
    stale.expected_revision = Some(record.revision.saturating_sub(1));
    assert!(
        fixture
            .service
            .human_present_team(stale, "stale".into(), "human:local".into())
            .await
            .is_err()
    );
    let mut other_team = request;
    other_team.session_id = foreign.id;
    assert_eq!(
        fixture
            .service
            .human_present_team(other_team, "foreign".into(), "human:local".into())
            .await
            .unwrap_err()
            .code,
        "team_group_scope_denied"
    );
}

#[tokio::test]
async fn human_presentation_recovers_after_acceptance_and_replays_the_cached_result() {
    let fixture = Fixture::new();
    let owner = fixture.session("Lead");
    let group = fixture.user_group(&owner);
    let request = TeamPresentationRequest {
        session_id: owner.id.clone(),
        group_ref: VibexUseRef::group(&group.group_id),
        expected_revision: None,
        activation_policy: PresentationActivationPolicy::IfCurrentTeam,
        focus_session_id: Some(owner.id),
    };
    let operation = fixture.interrupted_presentation(request.clone()).await;
    assert_eq!(operation.state, VibexUseOperationState::Accepted);
    assert!(operation.checkpoint.contains_key("request"));

    let recovered = fixture.reopened_service();
    let mut shell = recovered.presentation.attach();
    let service = recovered.clone();
    let recovery = tokio::spawn(async move { service.recover_operations().await });
    let pending = tokio::time::timeout(std::time::Duration::from_secs(5), shell.recv())
        .await
        .unwrap()
        .unwrap();
    let SessionGroupPresentationRequest::Apply { command, reply } = pending else {
        panic!("expected a recovered presentation");
    };
    assert!(command.presentation_only);
    assert_eq!(
        command.activation_policy,
        PresentationActivationPolicy::WhenUserReturns
    );
    assert_eq!(command.expected_revision, group.client_revision);
    reply
        .send(Ok(vibex_core::GroupPresentationReply {
            state: PresentationState::Presented,
            revision: 17,
            reason: None,
            message: None,
            applied_layout: None,
        }))
        .unwrap();
    assert_eq!(recovery.await.unwrap().unwrap(), 1);
    let replay = recovered
        .human_present_team(request, "interrupted-show".into(), "human:local".into())
        .await
        .unwrap();
    assert_eq!(replay.state, PresentationState::Presented);
    assert!(shell.try_recv().is_err());
    let conn = recovered.open().unwrap();
    assert_eq!(
        VibexUseOperationRepository::get(&conn, &operation.id)
            .unwrap()
            .unwrap()
            .state,
        VibexUseOperationState::Succeeded
    );
    let stored = GroupPresentationRepository::get(&conn, &group.group_id)
        .unwrap()
        .unwrap();
    assert!(!stored.created_by_caller);
    assert_eq!(stored.revision, group.revision);
}

#[tokio::test]
async fn human_presentation_recovery_cannot_present_a_newer_manual_layout() {
    let fixture = Fixture::new();
    let owner = fixture.session("Lead");
    let group = fixture.user_group(&owner);
    let request = TeamPresentationRequest {
        session_id: owner.id,
        group_ref: VibexUseRef::group(&group.group_id),
        expected_revision: None,
        activation_policy: PresentationActivationPolicy::IfCurrentTeam,
        focus_session_id: None,
    };
    let operation = fixture.interrupted_presentation(request.clone()).await;
    fixture
        .service
        .sync_user_group(
            &group.group_id,
            "New arrangement",
            &group.member_session_ids,
            &group.layout,
            23,
        )
        .unwrap();
    let recovered = fixture.reopened_service();
    let mut shell = recovered.presentation.attach();
    assert_eq!(recovered.recover_operations().await.unwrap(), 0);
    assert!(shell.try_recv().is_err());
    assert_eq!(
        recovered
            .human_present_team(request, "interrupted-show".into(), "human:local".into())
            .await
            .unwrap_err()
            .code,
        use_codes::PRESENTATION_LAYOUT_CONFLICT
    );
    let conn = recovered.open().unwrap();
    let operation = VibexUseOperationRepository::get(&conn, &operation.id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.state, VibexUseOperationState::Failed);
    assert_eq!(
        operation.error_code.as_deref(),
        Some(use_codes::PRESENTATION_LAYOUT_CONFLICT)
    );
    let stored = GroupPresentationRepository::get(&conn, &group.group_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, "New arrangement");
    assert_eq!(stored.client_revision, Some(23));
    assert!(!stored.created_by_caller);
}

fn team_control_message(
    target: &AgentSession,
    key: &str,
    provenance: MessageProvenance,
) -> SendAgentMessageRequest {
    SendAgentMessageRequest {
        session_id: target.id.clone(),
        message_idempotency_key: key.to_string(),
        desired_runtime: SessionRuntimeSelection::provider(
            target.agent_id.clone(),
            vibex_core::ProviderProfileId::parse("provider_fixture").unwrap(),
            "fixture-model",
        ),
        text: "Check the current changes".into(),
        attachments: Vec::new(),
        mentions: Vec::new(),
        reasoning_effort: None,
        correlation_id: None,
        delivery: UserMessageDelivery::Prompt,
        prompt_context: None,
        provenance,
    }
}

fn taskless_control_message(
    fixture: &Fixture,
    actor_session: &AgentSession,
    target: &AgentSession,
    key: &str,
) -> SendAgentMessageRequest {
    let conn = fixture.service.open().unwrap();
    let actor = fixture
        .service
        .human_actor(&conn, &actor_session.id)
        .unwrap();
    let arguments = serde_json::json!({
        "sessionRef": VibexUseRef::session(&target.id),
        "idempotencyKey": key,
        "text": "Check the current changes",
    });
    let (operation, claimed) = fixture
        .service
        .reserve_operation(
            &conn,
            &actor,
            VibexUseTool::SendMessage,
            key,
            &arguments_fingerprint(&arguments),
            &arguments,
        )
        .unwrap();
    assert!(claimed);
    team_control_message(
        target,
        key,
        MessageProvenance::DelegatedInput {
            actor_session_ref: VibexUseRef::session(&actor_session.id),
            task_ref: None,
            operation_ref: operation.operation_ref,
            actor_bot_id: None,
            actor_bot_name: None,
        },
    )
}

#[tokio::test]
async fn human_takeover_of_taskless_work_requires_a_new_control_intent_to_resume() {
    use vibex_core::MessageSubmissionStatus;
    use vibex_db::MessageSubmissionRepository;

    for external in [false, true] {
        for running in [false, true] {
            let fixture = Fixture::new();
            let parent = fixture.session("Automating parent");
            let navigation_parent = fixture.session("Navigation parent");
            let target = fixture.session("Taskless worker");
            fixture.own(
                if external {
                    &navigation_parent
                } else {
                    &parent
                },
                &target,
            );
            let access = SessionAccessRequest {
                grantee_session_id: parent.id.clone(),
                target_session_id: target.id.clone(),
                access: SessionAccess::Control,
            };
            let initial_grant = fixture
                .service
                .human_set_session_access(
                    access.clone(),
                    "initial-control".into(),
                    "human:local".into(),
                )
                .await
                .unwrap();
            if !external {
                // Exercise creation ownership without an explicit grant. The
                // earlier Control operation remains available for replay.
                fixture
                    .service
                    .human_set_session_access(
                        SessionAccessRequest {
                            access: SessionAccess::Revoke,
                            ..access.clone()
                        },
                        "keep-creation-ownership".into(),
                        "human:local".into(),
                    )
                    .await
                    .unwrap();
            }
            let mut conn = fixture.service.open().unwrap();
            assert_eq!(
                vibex_db::vibex_use_session_scope(&conn, &parent.id, &target.id).unwrap(),
                if external {
                    VibexUseScope::Controlled
                } else {
                    VibexUseScope::Owned
                }
            );
            let request = taskless_control_message(&fixture, &parent, &target, "before-takeover");
            let first = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &request,
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &first.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            let queued = if running {
                MessageSubmissionRepository::mark_about_to_prompt(&conn, &first.submission_id)
                    .unwrap();
                let request =
                    taskless_control_message(&fixture, &parent, &target, "next-old-round");
                let queued = MessageSubmissionRepository::enqueue(
                    &mut conn,
                    MessageSubmissionId::new(),
                    &request,
                )
                .unwrap();
                MessageSubmissionRepository::advance_status(
                    &conn,
                    &queued.submission_id,
                    MessageSubmissionStatus::AwaitingRuntime,
                    MessageSubmissionStatus::ReadyToDispatch,
                )
                .unwrap();
                queued
            } else {
                first.clone()
            };
            let automated = SessionControllerRepository::get(&conn, &target.id)
                .unwrap()
                .unwrap();
            assert!(!automated.human_controlled);
            assert!(automated.owner_task_id.is_none());

            let human_request =
                team_control_message(&target, "human-takeover", MessageProvenance::HumanInput);
            MessageSubmissionRepository::enqueue_with_mentions(
                &mut conn,
                MessageSubmissionId::new(),
                &human_request,
                "human:local",
            )
            .unwrap();
            let human = SessionControllerRepository::get(&conn, &target.id)
                .unwrap()
                .unwrap();
            assert!(human.human_controlled);
            assert!(human.revision > automated.revision);
            assert_eq!(
                MessageSubmissionRepository::mark_about_to_prompt(&conn, &queued.submission_id)
                    .unwrap_err()
                    .code,
                "vibex_use_controller_changed"
            );
            let blocked_request =
                taskless_control_message(&fixture, &parent, &target, "while-human-controls");
            assert_eq!(
                MessageSubmissionRepository::enqueue(
                    &mut conn,
                    MessageSubmissionId::new(),
                    &blocked_request,
                )
                .unwrap_err()
                .code,
                "vibex_use_controller_changed"
            );

            let recovered = fixture.reopened_service();
            let replay = recovered
                .human_set_session_access(
                    access.clone(),
                    "initial-control".into(),
                    "human:local".into(),
                )
                .await
                .unwrap();
            assert_eq!(replay, initial_grant);
            assert_eq!(
                SessionControllerRepository::get(&conn, &target.id).unwrap(),
                Some(human.clone())
            );
            let previous_grant =
                SessionGrantRepository::get(&conn, &parent.id, &target.id).unwrap();
            assert_eq!(previous_grant.is_some(), external);
            let handback = recovered
                .human_set_session_access(access, "return-control".into(), "human:local".into())
                .await
                .unwrap();
            assert!(handback.changed);
            let returned = SessionControllerRepository::get(&conn, &target.id)
                .unwrap()
                .unwrap();
            assert!(!returned.human_controlled);
            assert!(returned.revision > human.revision);
            let current_grant = SessionGrantRepository::get(&conn, &parent.id, &target.id)
                .unwrap()
                .unwrap();
            assert_eq!(current_grant.scope, "controlled");
            if let Some(previous_grant) = previous_grant {
                assert_eq!(current_grant.revision, previous_grant.revision);
            }
            // Handback authorizes new work; it cannot revive inputs admitted
            // under the controller revision that the human superseded.
            assert_eq!(
                MessageSubmissionRepository::mark_about_to_prompt(&conn, &queued.submission_id)
                    .unwrap_err()
                    .code,
                "vibex_use_controller_changed"
            );
            assert_eq!(
                MessageSubmissionRepository::get(&conn, &queued.submission_id)
                    .unwrap()
                    .unwrap()
                    .status,
                MessageSubmissionStatus::ReadyToDispatch
            );
            // Replaying the original human submission is also just a replay,
            // not a fresh takeover after the explicit return of control.
            MessageSubmissionRepository::enqueue_with_mentions(
                &mut conn,
                MessageSubmissionId::new(),
                &human_request,
                "human:local",
            )
            .unwrap();
            assert_eq!(
                SessionControllerRepository::get(&conn, &target.id).unwrap(),
                Some(returned)
            );

            if running {
                for statuses in [
                    MessageSubmissionStatus::AboutToPrompt,
                    MessageSubmissionStatus::Dispatched,
                    MessageSubmissionStatus::Completed,
                ]
                .windows(2)
                {
                    MessageSubmissionRepository::advance_status(
                        &conn,
                        &first.submission_id,
                        statuses[0],
                        statuses[1],
                    )
                    .unwrap();
                }
            }
            let fresh_request =
                taskless_control_message(&fixture, &parent, &target, "after-handback");
            let fresh = MessageSubmissionRepository::enqueue(
                &mut conn,
                MessageSubmissionId::new(),
                &fresh_request,
            )
            .unwrap();
            MessageSubmissionRepository::advance_status(
                &conn,
                &fresh.submission_id,
                MessageSubmissionStatus::AwaitingRuntime,
                MessageSubmissionStatus::ReadyToDispatch,
            )
            .unwrap();
            MessageSubmissionRepository::mark_about_to_prompt(&conn, &fresh.submission_id).unwrap();
            assert_eq!(
                VibexUseExecutionRepository::get_by_submission(&conn, &fresh.submission_id)
                    .unwrap()
                    .unwrap()
                    .outcome,
                ExecutionOutcome::Running
            );
            assert_eq!(
                SessionOwnershipRepository::parent_of(&conn, &target.id).unwrap(),
                Some(if external {
                    navigation_parent.id
                } else {
                    parent.id
                })
            );
        }
    }
}

#[tokio::test]
async fn human_handback_preserves_an_active_task_owner_and_rolls_back_foreign_grants() {
    use vibex_db::MessageSubmissionRepository;

    let fixture = Fixture::new();
    let owner = fixture.session("Task owner");
    let foreign = fixture.session("Another parent");
    let target = fixture.session("Task worker");
    fixture.own(&owner, &target);
    let mut conn = fixture.service.open().unwrap();
    let mut task = AgentDelegation::single_turn_legacy(
        owner.id.clone(),
        "owned-active-task",
        "Review",
        "Review this change",
        Some(target.agent_id.clone()),
        AgentDelegationStatus::Starting,
        unix_timestamp_ms(),
    );
    task.root_session_id = Some(owner.id.clone());
    task.child_session_id = Some(target.id.clone());
    let task = match AgentDelegationRepository::reserve_or_get(&mut conn, &task, 8).unwrap() {
        vibex_db::AgentDelegationReservation::Claimed(task) => task,
        other => panic!("expected a new task, got {other:?}"),
    };
    SessionControllerRepository::claim(&conn, &target.id, &task.id, &owner.id, None).unwrap();
    MessageSubmissionRepository::enqueue_with_mentions(
        &mut conn,
        MessageSubmissionId::new(),
        &team_control_message(
            &target,
            "human-controls-task",
            MessageProvenance::HumanInput,
        ),
        "human:local",
    )
    .unwrap();
    let before = SessionControllerRepository::get(&conn, &target.id)
        .unwrap()
        .unwrap();
    assert!(before.human_controlled);
    let error = fixture
        .service
        .human_set_session_access(
            SessionAccessRequest {
                grantee_session_id: foreign.id.clone(),
                target_session_id: target.id.clone(),
                access: SessionAccess::Control,
            },
            "foreign-handback".into(),
            "human:local".into(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "vibex_use_controller_changed");
    assert_eq!(
        SessionControllerRepository::get(&conn, &target.id).unwrap(),
        Some(before.clone())
    );
    assert!(
        SessionGrantRepository::get(&conn, &foreign.id, &target.id)
            .unwrap()
            .is_none()
    );
    let restored = fixture
        .service
        .human_set_session_access(
            SessionAccessRequest {
                grantee_session_id: owner.id.clone(),
                target_session_id: target.id.clone(),
                access: SessionAccess::Control,
            },
            "return-to-task-owner".into(),
            "human:local".into(),
        )
        .await
        .unwrap();
    assert!(restored.changed);
    let after = SessionControllerRepository::get(&conn, &target.id)
        .unwrap()
        .unwrap();
    assert!(!after.human_controlled);
    assert_eq!(after.owner_task_id, Some(task.id));
    assert_eq!(after.owner_parent_session_id, Some(owner.id));
    assert!(after.revision > before.revision);
}

/// The context a human prompt carries for `@`-mentioned conversations: the
/// route note, then one fenced block of digests that together stay within the
/// shared budget however many conversations were named.
#[test]
fn mention_context_appends_fenced_digests_within_one_shared_budget() {
    let fixture = Fixture::new();
    let mut conn = fixture.service.open().unwrap();
    let mut mentions = Vec::new();
    for index in 0..4 {
        let session = fixture.session(&format!("Referenced {index}"));
        for turn in 0..30 {
            TimelineRepository::append(
                &mut conn,
                &session.id,
                vibex_core::TimelineSource::Agent,
                TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                    text: format!("turn {turn} {}", "detail ".repeat(80)),
                    is_final: true,
                }),
                None,
                None,
                vibex_core::TimelineRedactionState::None,
            )
            .unwrap();
        }
        mentions.push(VibexUseMention::session(&session.id, Some("Referenced")));
    }
    let context = mention_prompt_context(&conn, &mentions).unwrap();
    let note = vibex_core::vibex_use_route_note(&mentions).unwrap();
    assert!(context.starts_with(&note), "the route note comes first");
    let quoted = &context[note.len()..];
    assert!(quoted.contains(read::DIGEST_FENCE_NOTICE));
    assert_eq!(quoted.matches(read::DIGEST_FENCE_BEGIN).count(), 1);
    assert!(quoted.trim_end().ends_with(read::DIGEST_FENCE_END));
    assert!(
        quoted.trim().chars().count() <= read::DIGEST_TOTAL_CHARS,
        "all digests share one budget: {}",
        quoted.trim().chars().count()
    );
    let digests = quoted.matches("Digest of conversation").count();
    assert!(
        (1..=MAX_REFERENCE_DIGESTS).contains(&digests),
        "at most three conversations are digested, got {digests}"
    );

    // An agent mention alone carries the route note and no digest block.
    let agent_only = vec![VibexUseMention::agent(
        &AgentId::parse("codex").unwrap(),
        &VibexUseRef::runtime_option("option_a"),
        Some("Codex"),
    )];
    let context = mention_prompt_context(&conn, &agent_only).unwrap();
    assert!(!context.contains(read::DIGEST_FENCE_BEGIN));
}

#[test]
fn referenceable_sessions_and_summaries_exclude_bot_sessions_and_bot_home_workspaces() {
    let fixture = Fixture::new();
    let project_session = fixture.session("Project conversation");
    let managed_project_session = fixture.session("Bot managed project session");

    let conn = fixture.service.open().unwrap();
    let bot_home_dir = fixture.directory.path().join("custom-bot-home");
    std::fs::create_dir_all(&bot_home_dir).unwrap();
    let (bot_project, bot_workspace) =
        WorkspaceRepository::ensure(&conn, &bot_home_dir, WorkspaceMode::CurrentCheckout).unwrap();
    let orphan_bot_dir = fixture
        .directory
        .path()
        .join(".vibex")
        .join("bots")
        .join("orphan-bot")
        .join("home");
    std::fs::create_dir_all(&orphan_bot_dir).unwrap();
    let (orphan_project, orphan_workspace) =
        WorkspaceRepository::ensure(&conn, &orphan_bot_dir, WorkspaceMode::CurrentCheckout)
            .unwrap();

    let now = unix_timestamp_ms();
    let insert_session = |title: &str,
                          project_id: &vibex_core::ProjectId,
                          workspace: &vibex_core::WorkspaceRecord| {
        let session = AgentSession {
            id: VibexSessionId::new(),
            title: title.to_string(),
            project_id: project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: WorkspaceMode::CurrentCheckout,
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
    };

    let bot_home_session = insert_session("Cat Home", &bot_project.id, &bot_workspace);
    let bot_thread_session = insert_session("Cat Topic", &bot_project.id, &bot_workspace);
    let bot_unlinked_home_session = insert_session("Cat Scratch", &bot_project.id, &bot_workspace);
    let orphan_bot_session =
        insert_session("Orphan Cat Home", &orphan_project.id, &orphan_workspace);

    let bot_id = vibex_core::BotId::new();
    let bot = vibex_core::BotRecord {
        id: bot_id.clone(),
        slug: "cat".to_string(),
        name: "Cat".to_string(),
        description: String::new(),
        backing_kind: vibex_core::BotBackingKind::LocalRuntime,
        cloud_assistant_account_id: None,
        template_id: None,
        avatar: vibex_core::BotAvatar::default(),
        reply_style: vibex_core::BotReplyStyle::Concise,
        soul: String::new(),
        soul_sha256: String::new(),
        paused: false,
        first_look_completed: false,
        default_runtime: None,
        autonomy_preset: vibex_core::BotAutonomyPreset::default(),
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        tools: Default::default(),
        execution_policy: Default::default(),
        allowed_project_ids: vec![project_session.project_id.clone()],
        skill_project_ids: Vec::new(),
        memory_config: Default::default(),
        look_around: Default::default(),
        accepted_offers: Vec::new(),
        peer_link_preset: Default::default(),
        home_workspace_id: bot_workspace.id.clone(),
        home_session_id: Some(bot_home_session.id.clone()),
        created_at_ms: now,
        updated_at_ms: now,
        archived_at_ms: None,
    };
    vibex_db::BotRepository::insert(&conn, &bot).unwrap();
    vibex_db::BotSessionRepository::link(
        &conn,
        &vibex_core::BotSessionLink {
            bot_id: bot_id.clone(),
            session_id: bot_home_session.id.clone(),
            kind: vibex_core::BotSessionKind::Home,
            external_ref: None,
            is_home: true,
            created_at_ms: now,
        },
    )
    .unwrap();
    vibex_db::BotSessionRepository::link(
        &conn,
        &vibex_core::BotSessionLink {
            bot_id: bot_id.clone(),
            session_id: bot_thread_session.id.clone(),
            kind: vibex_core::BotSessionKind::Thread,
            external_ref: None,
            is_home: false,
            created_at_ms: now,
        },
    )
    .unwrap();
    vibex_db::BotManagedSessionRepository::upsert(
        &conn,
        &vibex_core::BotManagedSessionRecord {
            bot_id: bot_id.clone(),
            session_id: managed_project_session.id.clone(),
            project_id: managed_project_session.project_id.clone(),
            workspace_id: managed_project_session.workspace_id.clone(),
            origin: vibex_core::BotManagedSessionOrigin::Created,
            state: vibex_core::BotManagedSessionState::Controlled,
            keep_open: false,
            item_id: None,
            note: None,
            created_at_ms: now,
            updated_at_ms: now,
        },
    )
    .unwrap();

    let expected: std::collections::BTreeSet<_> = [
        project_session.id.clone(),
        managed_project_session.id.clone(),
    ]
    .into_iter()
    .collect();

    let full: std::collections::BTreeSet<_> = fixture
        .service
        .referenceable_sessions("", 20)
        .unwrap()
        .into_iter()
        .map(|session| session.id)
        .collect();
    assert_eq!(full, expected);

    let summaries: std::collections::BTreeSet<_> = fixture
        .service
        .referenceable_session_summaries("", 20)
        .unwrap()
        .into_iter()
        .map(|summary| summary.session_id)
        .collect();
    assert_eq!(summaries, expected);

    // Searching specifically for a Bot session by title or id returns nothing.
    for query in [
        "Cat",
        "Orphan",
        bot_home_session.id.as_str(),
        bot_thread_session.id.as_str(),
        bot_unlinked_home_session.id.as_str(),
        orphan_bot_session.id.as_str(),
    ] {
        assert!(
            fixture
                .service
                .referenceable_sessions(query, 10)
                .unwrap()
                .is_empty(),
            "bot session should not match referenceable_sessions for query {query:?}"
        );
        assert!(
            fixture
                .service
                .referenceable_session_summaries(query, 10)
                .unwrap()
                .is_empty(),
            "bot session should not match referenceable_session_summaries for query {query:?}"
        );
    }
}

#[test]
fn referenceable_session_summaries_include_side_chat_parent_metadata_and_parent_title_search() {
    let fixture = Fixture::new();
    let parent = fixture.session("修复打开侧聊时轮次预览条抽搐问题");
    let side_chat = fixture.session("侧聊");
    let conn = fixture.service.open().unwrap();
    vibex_db::SessionSideChatRepository::link(&conn, &side_chat.id, &parent.id).unwrap();

    let all = fixture
        .service
        .referenceable_session_summaries("", 20)
        .unwrap();
    let side_summary = all
        .iter()
        .find(|summary| summary.session_id == side_chat.id)
        .expect("side chat should remain referenceable in @ suggestions");
    assert_eq!(
        side_summary.side_chat_parent_session_id.as_ref(),
        Some(&parent.id)
    );
    assert_eq!(
        side_summary.side_chat_parent_title.as_deref(),
        Some("修复打开侧聊时轮次预览条抽搐问题")
    );

    // Querying by the parent main session's title also surfaces its side chat.
    let by_parent = fixture
        .service
        .referenceable_session_summaries("轮次预览条", 20)
        .unwrap();
    assert!(
        by_parent.iter().any(|s| s.session_id == side_chat.id),
        "searching by parent title should match its linked side chat"
    );
}

#[tokio::test]
async fn project_session_cannot_mention_or_gain_scope_over_bot_session() {
    let fixture = Fixture::new();
    let project_session = fixture.session("Project session");

    let conn = fixture.service.open().unwrap();
    let bot_home_dir = fixture.directory.path().join("isolated-bot-home");
    std::fs::create_dir_all(&bot_home_dir).unwrap();
    let (bot_project, bot_workspace) =
        WorkspaceRepository::ensure(&conn, &bot_home_dir, WorkspaceMode::CurrentCheckout).unwrap();
    let now = unix_timestamp_ms();
    let bot_home_session = AgentSession {
        id: VibexSessionId::new(),
        title: "Nova Home".to_string(),
        project_id: bot_project.id,
        workspace_id: bot_workspace.id.clone(),
        workspace_root: bot_workspace.root_path,
        workspace_mode: WorkspaceMode::CurrentCheckout,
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
    SessionRepository::insert(&conn, &bot_home_session).unwrap();
    let bot_id = vibex_core::BotId::new();
    let bot = vibex_core::BotRecord {
        id: bot_id.clone(),
        slug: "nova".to_string(),
        name: "Nova".to_string(),
        description: String::new(),
        backing_kind: vibex_core::BotBackingKind::LocalRuntime,
        cloud_assistant_account_id: None,
        template_id: None,
        avatar: vibex_core::BotAvatar::default(),
        reply_style: vibex_core::BotReplyStyle::Concise,
        soul: String::new(),
        soul_sha256: String::new(),
        paused: false,
        first_look_completed: false,
        default_runtime: None,
        autonomy_preset: vibex_core::BotAutonomyPreset::default(),
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        tools: Default::default(),
        execution_policy: Default::default(),
        allowed_project_ids: Vec::new(),
        skill_project_ids: Vec::new(),
        memory_config: Default::default(),
        look_around: Default::default(),
        accepted_offers: Vec::new(),
        peer_link_preset: Default::default(),
        home_workspace_id: bot_workspace.id,
        home_session_id: Some(bot_home_session.id.clone()),
        created_at_ms: now,
        updated_at_ms: now,
        archived_at_ms: None,
    };
    vibex_db::BotRepository::insert(&conn, &bot).unwrap();
    vibex_db::BotSessionRepository::link(
        &conn,
        &vibex_core::BotSessionLink {
            bot_id,
            session_id: bot_home_session.id.clone(),
            kind: vibex_core::BotSessionKind::Home,
            external_ref: None,
            is_home: true,
            created_at_ms: now,
        },
    )
    .unwrap();
    drop(conn);

    // 1. Direct scope grant from a project session to a Bot session is rejected.
    let err = fixture
        .service
        .grant_session_scope(
            &project_session.id,
            &bot_home_session.id,
            VibexUseScope::Referenced,
            "human:local",
        )
        .unwrap_err();
    assert_eq!(err.code, "session_not_found");

    // 2. Human team session access grant to a Bot session is rejected.
    let err = fixture
        .service
        .human_set_session_access(
            SessionAccessRequest {
                grantee_session_id: project_session.id.clone(),
                target_session_id: bot_home_session.id.clone(),
                access: SessionAccess::Read,
            },
            "grant-bot-session".to_string(),
            "human:local".to_string(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "session_not_found");

    // 3. Human composer message referencing a Bot session is rejected before enqueue.
    let mut message = team_control_message(
        &project_session,
        "mention-bot-session",
        MessageProvenance::HumanInput,
    );
    message.text = "Please check @Nova Home".to_string();
    message.mentions = vec![VibexUseMention::session(
        &bot_home_session.id,
        Some("@Nova Home"),
    )];
    let err = fixture
        .service
        .human_send_message_with_mentions(
            HumanAgentMessageRequest {
                message: message.clone(),
                mentions: message.mentions.clone(),
                side_chat_parent_session_id: None,
                plugin_authoring_id: None,
            },
            "human:local".to_string(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "session_not_found");

    // 4. Even if a historical grant row exists in SQLite, a project session
    //    never resolves readable scope over a Bot session.
    let conn = fixture.service.open().unwrap();
    SessionGrantRepository::grant(
        &conn,
        &project_session.id,
        &bot_home_session.id,
        "referenced",
        "human:legacy",
    )
    .unwrap();
    let scope = vibex_db::vibex_use_session_scope(&conn, &project_session.id, &bot_home_session.id)
        .unwrap();
    assert!(!scope.can_read_content());
    assert_eq!(scope, VibexUseScope::ReadOnly);
}

#[tokio::test]
async fn vibex_interrupt_falls_back_to_active_session_turn_without_execution_record() {
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vibex_agent::{
        AgentProvider, ProviderCreateRequest, ProviderEvent, ProviderSessionHandle,
        ProviderTurnExecutionIdentity, ProviderTurnRequest, ProviderTurnResult,
    };
    use vibex_core::{
        AcpAdapterId, AgentRuntimeRouteKey, BindingState, ContinueAgentTurnRequest,
        NativeStateHomeId, ProviderBinding, ProviderCapabilities, ProviderKind, ProviderProfileId,
        RuntimeBinding, RuntimeBindingId, SessionRuntimeConfigState, SessionRuntimeSelection,
        TimelinePayload, TimelineRedactionState, TimelineSource, TransportKind, UserMessagePayload,
    };
    use vibex_db::{
        AgentSessionRuntimeRepository, ProviderProfileRepository, SessionRepository,
        TimelineRepository, open_database,
    };

    struct BlockingContinueProvider {
        identity: ProviderTurnExecutionIdentity,
        turn_started: Arc<tokio::sync::Notify>,
        interrupted: Arc<tokio::sync::Notify>,
        interrupt_calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl AgentProvider for BlockingContinueProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            let mut capabilities =
                ProviderCapabilities::conservative(ProviderKind::Acp, "vibex-interrupt-fallback");
            capabilities.interrupt = true;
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

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            _request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            self.turn_started.notify_one();
            self.interrupted.notified().await;
            Ok(ProviderTurnResult {
                stop_reason: Some("cancelled".to_string()),
                events: vec![ProviderEvent::provider(TimelinePayload::SystemNotice(
                    vibex_core::SystemNoticePayload {
                        level: vibex_core::SystemNoticeLevel::Info,
                        message: "ACP turn stopped: cancelled".to_string(),
                    },
                ))],
                binding_update: None,
                completed: false,
            })
        }

        async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
            self.interrupt_calls.fetch_add(1, Ordering::SeqCst);
            self.interrupted.notify_waiters();
            Ok(())
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("interrupt-fallback.db");
    let mut manager = AgentManager::new(&db_path).unwrap();
    let agent_id = AgentId::parse("interrupt-fallback-agent").unwrap();
    let adapter_id = AcpAdapterId::parse("interrupt-fallback-acp").unwrap();
    let provider_profile_id =
        ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string()).unwrap();

    let (parent, child, outsider, binding_id) = {
        let mut conn = open_database(&db_path).unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, directory.path(), WorkspaceMode::CurrentCheckout)
                .unwrap();
        let make_session = |title: &str| {
            let now = unix_timestamp_ms();
            let session = AgentSession {
                id: VibexSessionId::new(),
                title: title.to_string(),
                project_id: project.id.clone(),
                workspace_id: workspace.id.clone(),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: agent_id.clone(),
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
        };
        let parent = make_session("Parent");
        let child = make_session("Child");
        let outsider = make_session("Outsider");
        SessionOwnershipRepository::upsert(&conn, &child.id, &parent.id, None).unwrap();

        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id,
            "interrupt-fallback-model",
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
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "interrupt-fallback-acp@1".to_string(),
            native_session_id: Some("native-interrupt-fallback".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "interrupt-fallback-test".to_string(),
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
        TimelineRepository::append(
            &mut conn,
            &child.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "prior incomplete turn".to_string(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        (parent, child, outsider, binding.binding_id)
    };

    let turn_started = Arc::new(tokio::sync::Notify::new());
    let interrupted = Arc::new(tokio::sync::Notify::new());
    let interrupt_calls = Arc::new(AtomicUsize::new(0));
    manager
        .register_runtime(
            AgentRuntimeRouteKey {
                agent_id: agent_id.clone(),
                transport_kind: TransportKind::Acp,
                adapter_id,
            },
            Arc::new(BlockingContinueProvider {
                identity: ProviderTurnExecutionIdentity {
                    binding_id,
                    activation_generation: 0,
                    model_id: Some("interrupt-fallback-model".to_string()),
                },
                turn_started: turn_started.clone(),
                interrupted: interrupted.clone(),
                interrupt_calls: interrupt_calls.clone(),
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
        "team-test",
        manager.clone(),
        catalog,
        SessionGroupPresentationBridge::new(),
        SidebarOrganizationBridge::new(),
        1,
    );

    let mut session_interrupts = manager.subscribe_session_interrupts();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        manager.continue_turn_until_dispatched(ContinueAgentTurnRequest {
            session_id: child.id.clone(),
            correlation_id: None,
        }),
    )
    .await
    .expect("continue_turn should start")
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), turn_started.notified())
        .await
        .expect("continue_turn provider call should be active");
    assert!(manager.session_turn_in_flight(&child.id));
    assert!(
        vibex_db::VibexUseInterruptRepository::current_execution(
            &service.open().unwrap(),
            &child.id,
        )
        .unwrap()
        .is_none()
    );

    // 1. Unauthorized caller is still rejected before touching the active turn.
    let outsider_actor = VibexUseActor::new("team-test", outsider.id.clone(), 1);
    let unauth_err = service
        .interrupt(
            &outsider_actor,
            &serde_json::json!({
                "sessionRef": VibexUseRef::session(&child.id).as_uri(),
                "idempotencyKey": "outsider-interrupt",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(unauth_err.code, use_codes::NOT_FOUND_OR_NOT_AUTHORIZED);
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 0);

    // 2. Explicit expectedExecutionRef mismatch still fails with CONTROLLER_CHANGED.
    let parent_actor = VibexUseActor::new("team-test", parent.id.clone(), 1);
    let expected_err = service
        .interrupt(
            &parent_actor,
            &serde_json::json!({
                "sessionRef": VibexUseRef::session(&child.id).as_uri(),
                "expectedExecutionRef": VibexUseRef::execution(&VibexExecutionId::new()).as_uri(),
                "idempotencyKey": "mismatched-expected-execution",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(expected_err.code, use_codes::CONTROLLER_CHANGED);
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 0);

    // 3. Authorized interrupt without an execution record falls back to stopping
    //    the active session turn and broadcasts a session interrupt.
    let fallback_request = serde_json::json!({
        "sessionRef": VibexUseRef::session(&child.id).as_uri(),
        "idempotencyKey": "interrupt-active-continue-turn",
    });
    let accepted = service
        .interrupt(&parent_actor, &fallback_request)
        .await
        .unwrap();
    assert_eq!(accepted["status"], "accepted");
    assert!(accepted["executionRef"].is_null());
    assert_eq!(
        accepted["message"],
        "interrupt requested for the active session turn"
    );
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);

    let interrupted_session_id =
        tokio::time::timeout(std::time::Duration::from_secs(2), session_interrupts.recv())
            .await
            .expect("session interrupt broadcast should fire")
            .unwrap();
    assert_eq!(interrupted_session_id, child.id);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let state = SessionRepository::get(&service.open().unwrap(), &child.id)
            .unwrap()
            .unwrap()
            .state;
        if state == AgentSessionState::Idle && !manager.session_turn_in_flight(&child.id) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "interrupted continue_turn should settle back to Idle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // 4. Idempotent replay succeeds without re-invoking provider.interrupt.
    let replayed = service
        .interrupt(&parent_actor, &fallback_request)
        .await
        .unwrap();
    assert_eq!(replayed["replayed"], true);
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);

    // 5. Once Idle with no active execution or turn, a fresh interrupt remains a noop.
    let idle_noop = service
        .interrupt(
            &parent_actor,
            &serde_json::json!({
                "sessionRef": VibexUseRef::session(&child.id).as_uri(),
                "idempotencyKey": "interrupt-after-idle",
            }),
        )
        .await
        .unwrap();
    assert_eq!(idle_noop["status"], "accepted");
    assert!(idle_noop["executionRef"].is_null());
    assert_eq!(
        idle_noop["message"],
        "there is no active execution to interrupt"
    );
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn vibex_send_message_delivery_modes_native_steering_fallback_and_idempotency() {
    use async_trait::async_trait;
    use std::sync::Mutex as StdMutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use vibex_agent::{
        AgentProvider, ProviderCreateRequest, ProviderEvent, ProviderSessionHandle,
        ProviderSteerOutcome, ProviderSteerRequest, ProviderTurnExecutionIdentity,
        ProviderTurnRequest, ProviderTurnResult,
    };
    use vibex_core::{
        AcpAdapterId, AgentRuntimeRouteKey, BindingState, ContinueAgentTurnRequest,
        MessageProvenance, NativeStateHomeId, ProviderBinding, ProviderCapabilities, ProviderKind,
        ProviderProfileId, RuntimeBinding, RuntimeBindingId, SessionRuntimeConfigState,
        SessionRuntimeSelection, TimelinePayload, TimelineRedactionState, TimelineSource,
        TransportKind, UserMessageDelivery, UserMessagePayload, VibexUseToolHost,
    };
    use vibex_db::{
        AgentSessionRuntimeRepository, MessageSubmissionRepository, ProviderProfileRepository,
        SessionRepository, TimelineRepository, open_database,
    };

    struct SteeringTestProvider {
        identity: ProviderTurnExecutionIdentity,
        supports_steering: Arc<AtomicBool>,
        steer_calls: Arc<AtomicUsize>,
        steered_texts: Arc<StdMutex<Vec<String>>>,
        turn_started: Arc<tokio::sync::Notify>,
        interrupted: Arc<tokio::sync::Notify>,
        interrupt_calls: Arc<AtomicUsize>,
        send_turn_calls: Arc<AtomicUsize>,
        dispatched_prompts: Arc<StdMutex<Vec<String>>>,
    }

    #[async_trait]
    impl AgentProvider for SteeringTestProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            let mut capabilities =
                ProviderCapabilities::conservative(ProviderKind::Acp, "vibex-steering-test");
            capabilities.interrupt = true;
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

        async fn prepare_turn_execution(
            &self,
            _handle: &ProviderSessionHandle,
            _request: &ProviderTurnRequest,
        ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
            Ok(Some(self.identity.clone()))
        }

        async fn native_steering_supported(&self, _binding: &ProviderBinding) -> bool {
            self.supports_steering.load(Ordering::SeqCst)
        }

        async fn steer_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderSteerRequest,
        ) -> VibexResult<ProviderSteerOutcome> {
            self.steer_calls.fetch_add(1, Ordering::SeqCst);
            self.steered_texts.lock().unwrap().push(request.text);
            Ok(ProviderSteerOutcome::Injected)
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            let n = self.send_turn_calls.fetch_add(1, Ordering::SeqCst);
            self.dispatched_prompts
                .lock()
                .unwrap()
                .push(request.text.clone());
            if n == 0 {
                self.turn_started.notify_one();
                self.interrupted.notified().await;
                Ok(ProviderTurnResult {
                    stop_reason: Some("cancelled".to_string()),
                    events: vec![ProviderEvent::provider(TimelinePayload::SystemNotice(
                        vibex_core::SystemNoticePayload {
                            level: vibex_core::SystemNoticeLevel::Info,
                            message: "ACP turn stopped: cancelled".to_string(),
                        },
                    ))],
                    binding_update: None,
                    completed: false,
                })
            } else {
                Ok(ProviderTurnResult {
                    stop_reason: Some("end_turn".to_string()),
                    events: vec![ProviderEvent::provider(TimelinePayload::AgentMessage(
                        vibex_core::AgentMessagePayload {
                            text: "handled replacement turn".to_string(),
                            is_final: true,
                        },
                    ))],
                    binding_update: None,
                    completed: true,
                })
            }
        }

        async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
            self.interrupt_calls.fetch_add(1, Ordering::SeqCst);
            self.interrupted.notify_waiters();
            Ok(())
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let db_path = directory.path().join("send-message-steering.db");
    let mut manager = AgentManager::new(&db_path).unwrap();
    let agent_id = AgentId::parse("steering-test-agent").unwrap();
    let adapter_id = AcpAdapterId::parse("steering-test-acp").unwrap();
    let provider_profile_id =
        ProviderProfileId::parse(ProviderKind::Acp.local_default_profile_id().to_string()).unwrap();

    let (parent, child, binding_id) = {
        let mut conn = open_database(&db_path).unwrap();
        ProviderProfileRepository::ensure_local_defaults(&conn).unwrap();
        let (project, workspace) =
            WorkspaceRepository::ensure(&conn, directory.path(), WorkspaceMode::CurrentCheckout)
                .unwrap();
        let make_session = |title: &str| {
            let now = unix_timestamp_ms();
            let session = AgentSession {
                id: VibexSessionId::new(),
                title: title.to_string(),
                project_id: project.id.clone(),
                workspace_id: workspace.id.clone(),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                agent_id: agent_id.clone(),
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
        };
        let parent = make_session("Parent");
        let child = make_session("Child");
        SessionOwnershipRepository::upsert(&conn, &child.id, &parent.id, None).unwrap();

        let selection = SessionRuntimeSelection::provider(
            agent_id.clone(),
            provider_profile_id.clone(),
            "steering-test-model",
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
            adapter_id: adapter_id.clone(),
            adapter_version: "1.0.0".to_string(),
            adapter_compatibility_identity: "steering-test-acp@1".to_string(),
            native_session_id: Some("native-steering-test".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "steering-test".to_string(),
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
        TimelineRepository::append(
            &mut conn,
            &child.id,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "initial user turn".to_string(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            None,
            None,
            TimelineRedactionState::None,
        )
        .unwrap();
        (parent, child, binding.binding_id)
    };

    let supports_steering = Arc::new(AtomicBool::new(true));
    let steer_calls = Arc::new(AtomicUsize::new(0));
    let steered_texts = Arc::new(StdMutex::new(Vec::new()));
    let turn_started = Arc::new(tokio::sync::Notify::new());
    let interrupted = Arc::new(tokio::sync::Notify::new());
    let interrupt_calls = Arc::new(AtomicUsize::new(0));
    let send_turn_calls = Arc::new(AtomicUsize::new(0));
    let dispatched_prompts = Arc::new(StdMutex::new(Vec::new()));

    manager
        .register_runtime(
            AgentRuntimeRouteKey {
                agent_id: agent_id.clone(),
                transport_kind: TransportKind::Acp,
                adapter_id,
            },
            Arc::new(SteeringTestProvider {
                identity: ProviderTurnExecutionIdentity {
                    binding_id: binding_id.clone(),
                    activation_generation: 0,
                    model_id: Some("steering-test-model".to_string()),
                },
                supports_steering: supports_steering.clone(),
                steer_calls: steer_calls.clone(),
                steered_texts: steered_texts.clone(),
                turn_started: turn_started.clone(),
                interrupted: interrupted.clone(),
                interrupt_calls: interrupt_calls.clone(),
                send_turn_calls: send_turn_calls.clone(),
                dispatched_prompts: dispatched_prompts.clone(),
            }),
        )
        .unwrap();
    let manager = Arc::new(manager);
    struct StaticSelection {
        selection: SessionRuntimeSelection,
        binding_id: RuntimeBindingId,
    }
    #[async_trait]
    impl vibex_agent::MessageRuntimeSelection for StaticSelection {
        fn get_selection_state(
            &self,
            _session_id: &VibexSessionId,
        ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
            Ok(vibex_core::AgentSessionRuntimeSelectionState {
                desired: self.selection.clone(),
                effective: self.selection.clone(),
                status: vibex_core::SessionRuntimeSelectionStatus::Ready,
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
            _request: vibex_core::SetDesiredAgentSessionRuntimeRequest,
        ) -> VibexResult<vibex_core::AgentSessionRuntimeSelectionState> {
            unreachable!("runtime already ready")
        }

        async fn force_fresh_runtime(
            &self,
            _session_id: &VibexSessionId,
            _idempotency_key: String,
            _target: SessionRuntimeSelection,
        ) -> VibexResult<vibex_core::SwitchAgentSessionRuntimeResponse> {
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

    let selection = SessionRuntimeSelection::provider(
        agent_id.clone(),
        provider_profile_id,
        "steering-test-model",
    );
    let dispatcher: Arc<dyn vibex_agent::MessageDispatchExecutor> = manager.clone();
    let coordinator = Arc::new(
        vibex_agent::MessageSubmissionCoordinator::new(
            &db_path,
            Arc::new(StaticSelection {
                selection,
                binding_id,
            }),
            Arc::downgrade(&dispatcher),
            vibex_agent::MessageSubmissionCoordinatorConfig {
                poll_interval: std::time::Duration::from_millis(5),
                fallback_poll_interval: std::time::Duration::from_millis(5),
            },
        )
        .unwrap(),
    );
    manager
        .install_message_submission_coordinator(&coordinator)
        .unwrap();

    let catalog = Arc::new(RuntimeOptionCatalogService::new(
        manager.clone(),
        ProviderConfigService::new(&db_path),
    ));
    let service = VibexUseService::new(
        &db_path,
        "steer-test",
        manager.clone(),
        catalog,
        SessionGroupPresentationBridge::new(),
        SidebarOrganizationBridge::new(),
        1,
    );
    let parent_actor = VibexUseActor::new("steer-test", parent.id.clone(), 1);
    let child_ref = VibexUseRef::session(&child.id).as_uri();

    // 1. vibex_get_session reports supportsNativeSteering accurately.
    let info = service
        .call(
            parent_actor.clone(),
            VibexUseTool::GetSession,
            serde_json::json!({ "sessionRef": child_ref }),
        )
        .await
        .unwrap();
    assert_eq!(info["supportsNativeSteering"], true);

    supports_steering.store(false, Ordering::SeqCst);
    let info_off = service
        .call(
            parent_actor.clone(),
            VibexUseTool::GetSession,
            serde_json::json!({ "sessionRef": child_ref }),
        )
        .await
        .unwrap();
    assert_eq!(info_off["supportsNativeSteering"], false);
    supports_steering.store(true, Ordering::SeqCst);

    // 2. delivery=steer on an Idle session fails cleanly with session_not_steerable.
    let idle_steer_err = service
        .call(
            parent_actor.clone(),
            VibexUseTool::SendMessage,
            serde_json::json!({
                "idempotencyKey": "steer-idle-1",
                "sessionRef": child_ref,
                "text": "should fail on idle",
                "delivery": "steer",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        idle_steer_err.code,
        vibex_core::vibex_use_codes::SESSION_NOT_STEERABLE
    );

    // 3. Start an active blocking turn in the child session.
    let started_wait = turn_started.notified();
    let continue_manager = manager.clone();
    let continue_sid = child.id.clone();
    let active_turn_task = tokio::spawn(async move {
        continue_manager
            .continue_turn(ContinueAgentTurnRequest {
                session_id: continue_sid,
                correlation_id: None,
            })
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), started_wait)
        .await
        .expect("blocking turn should start");

    // 4. delivery=steer succeeds natively, propagates DelegatedInput provenance,
    //    and idempotent replay does not double-steer.
    let steer_args = serde_json::json!({
        "idempotencyKey": "steer-live-1",
        "sessionRef": child_ref,
        "text": "narrow down to crate tests",
        "delivery": "steer",
    });
    let steered = service
        .call(
            parent_actor.clone(),
            VibexUseTool::SendMessage,
            steer_args.clone(),
        )
        .await
        .unwrap();
    assert_eq!(steered["status"], "steered");
    assert_eq!(steered["delivery"], "steer");
    assert_eq!(steered["queued"], false);
    assert_eq!(steer_calls.load(Ordering::SeqCst), 1);

    // Verify timeline recorded DelegatedInput provenance (not HumanInput) and Steer delivery.
    {
        let conn = service.open().unwrap();
        let page = TimelineRepository::fetch_before(&conn, &child.id, None, 10).unwrap();
        let last_user = page
            .items
            .iter()
            .rev()
            .find_map(|item| match &item.payload {
                TimelinePayload::UserMessage(payload) => Some(payload),
                _ => None,
            })
            .expect("steered user message should be appended");
        assert_eq!(last_user.text, "narrow down to crate tests");
        assert_eq!(last_user.delivery, UserMessageDelivery::Steer);
        assert!(matches!(
            last_user.provenance,
            MessageProvenance::DelegatedInput { .. }
        ));
    }

    // Replaying the exact same idempotencyKey returns the cached operation without double-steering.
    let replayed_steer = service
        .call(parent_actor.clone(), VibexUseTool::SendMessage, steer_args)
        .await
        .unwrap();
    assert_eq!(replayed_steer["replayed"], true);
    assert_eq!(replayed_steer["status"], "steered");
    assert_eq!(steer_calls.load(Ordering::SeqCst), 1);

    // 5. When native steering is unsupported:
    //    - delivery=steer fails with capability_unavailable
    //    - delivery=queue stays normal queued behind the active turn
    //    - delivery=steer_or_interrupt atomically interrupts the active turn and jumps ahead of queue
    supports_steering.store(false, Ordering::SeqCst);
    let unsupported_err = service
        .call(
            parent_actor.clone(),
            VibexUseTool::SendMessage,
            serde_json::json!({
                "idempotencyKey": "steer-unsupported-1",
                "sessionRef": child_ref,
                "text": "cannot steer natively",
                "delivery": "steer",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        unsupported_err.code,
        vibex_core::vibex_use_codes::CAPABILITY_UNAVAILABLE
    );

    // Queue a lower-priority message first (default delivery=queue).
    let queued_low = service
        .call(
            parent_actor.clone(),
            VibexUseTool::SendMessage,
            serde_json::json!({
                "idempotencyKey": "queue-normal-1",
                "sessionRef": child_ref,
                "text": "normal queued follow-up",
            }),
        )
        .await
        .unwrap();
    assert_eq!(queued_low["status"], "enqueued");
    assert_eq!(queued_low["delivery"], "queue");
    let low_sub_id =
        vibex_core::MessageSubmissionId::parse(queued_low["submissionId"].as_str().unwrap())
            .unwrap();

    // Now send with delivery=steer_or_interrupt: falls back to atomic interrupt + prioritized send.
    let fallback_args = serde_json::json!({
        "idempotencyKey": "steer-or-interrupt-fallback-1",
        "sessionRef": child_ref,
        "text": "urgent pivot message",
        "delivery": "steer_or_interrupt",
    });
    let fallback_res = service
        .call(
            parent_actor.clone(),
            VibexUseTool::SendMessage,
            fallback_args.clone(),
        )
        .await
        .unwrap();
    assert_eq!(fallback_res["status"], "enqueued");
    assert_eq!(fallback_res["delivery"], "interrupt_and_send");
    assert_eq!(fallback_res["interrupted"], true);
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);

    let urgent_sub_id =
        vibex_core::MessageSubmissionId::parse(fallback_res["submissionId"].as_str().unwrap())
            .unwrap();
    {
        let conn = service.open().unwrap();
        let low_rec = MessageSubmissionRepository::get(&conn, &low_sub_id)
            .unwrap()
            .unwrap();
        let urgent_rec = MessageSubmissionRepository::get(&conn, &urgent_sub_id)
            .unwrap()
            .unwrap();
        assert!(
            urgent_rec.submission_sequence < low_rec.submission_sequence,
            "prioritized fallback submission must sort ahead of normal queued submission"
        );
    }

    // Replaying steer_or_interrupt with the same idempotencyKey must not double-interrupt.
    let replayed_fallback = service
        .call(
            parent_actor.clone(),
            VibexUseTool::SendMessage,
            fallback_args,
        )
        .await
        .unwrap();
    assert_eq!(replayed_fallback["replayed"], true);
    assert_eq!(replayed_fallback["delivery"], "interrupt_and_send");
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);

    // Invalid delivery value returns request_invalid.
    let invalid_err = service
        .call(
            parent_actor,
            VibexUseTool::SendMessage,
            serde_json::json!({
                "idempotencyKey": "invalid-delivery-1",
                "sessionRef": child_ref,
                "text": "bad mode",
                "delivery": "bogus",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        invalid_err.code,
        vibex_core::vibex_use_codes::REQUEST_INVALID
    );

    let _ = active_turn_task.await;

    // Wait for both queued submissions to actually execute on the provider and
    // verify the prioritized `steer_or_interrupt` message executed BEFORE the
    // earlier normal `queue` message (even though `queue-normal-1` had already
    // parked in the coordinator waiting for the blocking turn to end).
    let drain_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if dispatched_prompts.lock().unwrap().len() >= 3 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < drain_deadline,
            "timed out waiting for prioritized + queued submissions to dispatch: {:?}",
            dispatched_prompts.lock().unwrap()
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let prompts = dispatched_prompts.lock().unwrap().clone();
    assert!(
        prompts[1].contains("urgent pivot message"),
        "expected urgent prioritized prompt to execute first after interrupt, got: {prompts:?}"
    );
    assert!(
        prompts[2].contains("normal queued follow-up"),
        "expected earlier queued prompt to execute after urgent prompt, got: {prompts:?}"
    );

    // 6. Calling interrupt_and_send on an already-Idle session must NOT report
    //    interrupted=true or mark UserMessageDelivery::Resend.
    let idle_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let state = SessionRepository::get(&service.open().unwrap(), &child.id)
            .unwrap()
            .unwrap()
            .state;
        if state == AgentSessionState::Idle && !manager.session_turn_in_flight(&child.id) {
            break;
        }
        assert!(tokio::time::Instant::now() < idle_deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let idle_interrupt_send = service
        .call(
            VibexUseActor::new("steer-test", parent.id.clone(), 1),
            VibexUseTool::SendMessage,
            serde_json::json!({
                "idempotencyKey": "interrupt-and-send-on-idle",
                "sessionRef": child_ref,
                "text": "fresh send while idle",
                "delivery": "interrupt_and_send",
            }),
        )
        .await
        .unwrap();
    assert!(
        idle_interrupt_send.get("interrupted").is_none()
            || idle_interrupt_send["interrupted"] == false,
        "idle interrupt_and_send must not report interrupted=true: {idle_interrupt_send}"
    );
    assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);
    let idle_sub_id = vibex_core::MessageSubmissionId::parse(
        idle_interrupt_send["submissionId"].as_str().unwrap(),
    )
    .unwrap();
    {
        let conn = service.open().unwrap();
        let payload = MessageSubmissionRepository::get_payload(&conn, &idle_sub_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            payload.request.delivery,
            UserMessageDelivery::Prompt,
            "idle interrupt_and_send must use Prompt delivery rather than Resend"
        );
    }
}

#[tokio::test]
async fn human_session_tree_excludes_hidden_bot_standby_topics() {
    let fixture = Fixture::new();
    let visible_project_session = fixture.session("Visible conversation");
    let visible_bot_home = fixture.session("Visible Bot Home");
    let hidden_standby_topic = fixture.session("Hidden Standby Topic");

    {
        let conn = fixture.service.open().unwrap();
        let now = unix_timestamp_ms();
        let bot_id = vibex_core::BotId::new();
        let bot = vibex_core::BotRecord {
            id: bot_id.clone(),
            slug: "standby-tree-test".to_string(),
            name: "Standby Tree Test".to_string(),
            description: String::new(),
            backing_kind: vibex_core::BotBackingKind::LocalRuntime,
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: vibex_core::BotAvatar::default(),
            reply_style: vibex_core::BotReplyStyle::Concise,
            soul: String::new(),
            soul_sha256: String::new(),
            paused: false,
            first_look_completed: false,
            default_runtime: None,
            autonomy_preset: vibex_core::BotAutonomyPreset::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: Default::default(),
            execution_policy: Default::default(),
            allowed_project_ids: vec![visible_project_session.project_id.clone()],
            skill_project_ids: Vec::new(),
            memory_config: Default::default(),
            look_around: Default::default(),
            accepted_offers: Vec::new(),
            peer_link_preset: Default::default(),
            home_workspace_id: visible_bot_home.workspace_id.clone(),
            home_session_id: Some(visible_bot_home.id.clone()),
            created_at_ms: now,
            updated_at_ms: now,
            archived_at_ms: None,
        };
        vibex_db::BotRepository::insert(&conn, &bot).unwrap();
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot_id.clone(),
                session_id: visible_bot_home.id.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: now,
            },
        )
        .unwrap();
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id,
                session_id: hidden_standby_topic.id.clone(),
                kind: vibex_core::BotSessionKind::StandbyTopic,
                external_ref: Some("fp-standby".to_string()),
                is_home: false,
                created_at_ms: now,
            },
        )
        .unwrap();
    }

    for include_archived in [false, true] {
        let page = fixture
            .service
            .human_session_tree(SessionTreeRequest {
                include_archived,
                ..Default::default()
            })
            .await
            .unwrap();
        let node_ids: std::collections::BTreeSet<_> = page
            .nodes
            .iter()
            .filter_map(|node| node.session_ref.session_id())
            .collect();
        let registry_ids: std::collections::BTreeSet<_> = page
            .registry
            .iter()
            .map(|session| session.id.clone())
            .collect();
        assert!(
            !node_ids.contains(&hidden_standby_topic.id),
            "hidden standby_topic must not appear as a session tree root (include_archived={include_archived})"
        );
        assert!(
            !registry_ids.contains(&hidden_standby_topic.id),
            "hidden standby_topic must not appear in session tree registry (include_archived={include_archived})"
        );
        assert!(node_ids.contains(&visible_project_session.id));
        assert!(node_ids.contains(&visible_bot_home.id));
    }

    let conn = fixture.service.open().unwrap();
    let root_ids: std::collections::BTreeSet<_> =
        SessionRepository::list_root_sessions(&conn, false)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
    assert!(!root_ids.contains(&hidden_standby_topic.id));
    assert!(root_ids.contains(&visible_project_session.id));
    assert!(root_ids.contains(&visible_bot_home.id));
}

#[tokio::test]
async fn human_session_tree_child_query_drives_from_parent_ownership_index() {
    let fixture = Fixture::new();
    let parent = fixture.session("Parent session");
    let child = fixture.session("Child session");
    let leaf = fixture.session("Leaf session");
    fixture.own(&parent, &child);

    let conn = fixture.service.open().unwrap();
    let mut plan_stmt = conn
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            team::HUMAN_SESSION_TREE_CHILDREN_SQL
        ))
        .unwrap();
    let plan: Vec<String> = plan_stmt
        .query_map(
            rusqlite::params![parent.id.as_str(), "", false, 51_i64],
            |row| row.get::<_, String>(3),
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|step| step.contains("idx_session_ownership_parent")),
        "expected child session tree query to drive from idx_session_ownership_parent, got: {plan:?}"
    );
    assert!(
        !plan
            .iter()
            .any(|step| step.contains("SCAN s") || step.contains("(session_id>?)")),
        "child session tree query must not scan agent_sessions, got: {plan:?}"
    );

    let parent_page = fixture
        .service
        .human_session_tree(SessionTreeRequest {
            parent_session_id: Some(parent.id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    let child_ids: Vec<_> = parent_page
        .nodes
        .iter()
        .filter_map(|node| node.session_ref.session_id())
        .collect();
    assert_eq!(child_ids, vec![child.id.clone()]);
    assert_eq!(parent_page.ancestors.len(), 1);
    assert_eq!(
        parent_page.ancestors[0].session_ref.session_id(),
        Some(parent.id.clone())
    );

    // Repeat on a leaf session to exercise the cached read connection and empty-branch fast path.
    let leaf_page = fixture
        .service
        .human_session_tree(SessionTreeRequest {
            parent_session_id: Some(leaf.id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(leaf_page.nodes.is_empty());
    assert_eq!(leaf_page.ancestors.len(), 1);
    assert_eq!(
        leaf_page.ancestors[0].session_ref.session_id(),
        Some(leaf.id.clone())
    );
}
