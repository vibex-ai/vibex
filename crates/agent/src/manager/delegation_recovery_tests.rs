use super::*;
use crate::test_support::TestRuntimeHarness;
use vibex_core::{
    AgentSessionRuntimeSelectionState, DelegationCompletionPolicy, DelegationOwnershipKind,
    RuntimeSelectionInteraction, SetDesiredAgentSessionRuntimeRequest, VibexUseOperation,
    VibexUseOperationResource, VibexUseOperationState,
};
use vibex_db::{
    SessionControllerRepository, SessionGrantRepository, VibexUseCancellationRepository,
    VibexUseInterruptRepository, VibexUseOperationRepository,
};

/// A provider that accepts permission resolutions.
///
/// `CompletingTurnProvider` declares the conservative capability set, which has
/// `permission_requests: false` — the manager refuses to route a resolution to
/// a provider that never raised one. This provider declares the capability and
/// otherwise behaves like the completing one, so an approval can be exercised
/// without a real ACP process.
struct PermissionResolvingProvider;

#[async_trait]
impl AgentProvider for PermissionResolvingProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Acp
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut capabilities = CompletingTurnProvider.capabilities();
        capabilities.permission_requests = true;
        capabilities
    }

    async fn create_session(
        &self,
        _request: ProviderCreateRequest,
    ) -> VibexResult<ProviderSessionHandle> {
        unreachable!("the test harness owns runtime materialization")
    }

    async fn resume_session(&self, binding: ProviderBinding) -> VibexResult<ProviderSessionHandle> {
        Ok(ProviderSessionHandle {
            binding,
            capabilities: self.capabilities(),
        })
    }

    async fn send_turn(
        &self,
        handle: ProviderSessionHandle,
        request: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult> {
        // The turn itself is the completing provider's; only the capability set
        // differs, so the approval path is what this test exercises.
        CompletingTurnProvider.send_turn(handle, request).await
    }

    async fn resolve_permission(&self, _request: ProviderPermissionResolution) -> VibexResult<()> {
        // Accepting is the point: the manager has already validated and stored
        // the resolution, and a real ACP process would now unblock.
        Ok(())
    }
}

struct DelegationFixture {
    harness: TestRuntimeHarness,
    parent: AgentSession,
    selection: SessionRuntimeSelection,
    db_path: PathBuf,
    _directory: tempfile::TempDir,
}

impl DelegationFixture {
    async fn new() -> Self {
        Self::with_provider(Arc::new(CompletingTurnProvider)).await
    }

    async fn with_provider(provider: Arc<dyn AgentProvider>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("delegation.db");
        let harness = TestRuntimeHarness::new(&db_path, AgentId::parse("codex").unwrap(), provider);
        let selection = harness
            .resolve_initial_runtime_selection(None, ProviderKind::Codex, None, None)
            .unwrap();
        let parent = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: selection.clone(),
                workspace_root: directory.path().to_string_lossy().into_owned(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Delegation parent".into()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        Self {
            harness,
            parent,
            selection,
            db_path,
            _directory: directory,
        }
    }

    fn request(&self, key: &str) -> CreateAgentDelegationRequest {
        CreateAgentDelegationRequest {
            parent_session_id: self.parent.id.clone(),
            idempotency_key: key.into(),
            task: "Review the change and report its result".into(),
            attachments: Vec::new(),
            title: Some("Review".into()),
            agent_id: None,
            provider_profile_id: None,
            model: None,
            reasoning_effort: None,
            mode_id: None,
            completion_policy: DelegationCompletionPolicy::OwnerReview,
            ownership_kind: DelegationOwnershipKind::OwnedChild,
            context_refs: Vec::new(),
            acceptance_criteria: vec!["Explain the observed behavior".into()],
            follows_task_id: None,
            existing_session_id: None,
            runtime_selection: None,
            prompt_context: None,
            operation_id: None,
            workspace_root: None,
            workspace_mode: None,
            detach_from_parent_tree: false,
        }
    }

    fn reserve_task(&self, request: &CreateAgentDelegationRequest) -> AgentDelegation {
        let mut conn = self.harness.open_migrated().unwrap();
        let mut task = AgentDelegation::single_turn_legacy(
            self.parent.id.clone(),
            request.idempotency_key.clone(),
            "Review",
            request.task.clone(),
            Some(self.parent.agent_id.clone()),
            AgentDelegationStatus::Starting,
            unix_timestamp_ms(),
        );
        task.root_session_id = Some(self.parent.id.clone());
        task.completion_policy = request.completion_policy;
        task.requested_runtime = Some(delegation_runtime_summary(&self.selection));
        task.payload_fingerprint = Some(request.payload_fingerprint());
        match AgentDelegationRepository::reserve_or_get(&mut conn, &task, 8).unwrap() {
            AgentDelegationReservation::Claimed(task) => task,
            other => panic!("expected a new task, got {other:?}"),
        }
    }

    fn operation(&self, key: &str) -> Option<VibexUseOperation> {
        let manager = self.harness.manager();
        VibexUseOperationRepository::get_by_key(
            &manager.open_migrated().unwrap(),
            &format!("{}\u{1f}{}", manager.vibex_use_authority(), self.parent.id),
            "vibex_delegate_legacy",
            key,
        )
        .unwrap()
    }

    async fn wait_for_task(&self, id: &AgentDelegationId) -> AgentDelegation {
        wait_for(|| {
            let task = self
                .harness
                .get_agent_delegation(&self.parent.id, id)
                .unwrap();
            (task.phase() == DelegationTaskPhase::AwaitingReview || task.phase().is_terminal())
                .then_some(task)
        })
        .await
    }

    async fn switch_mode(
        &self,
        session_id: &VibexSessionId,
        mode: &str,
    ) -> AgentSessionRuntimeSelectionState {
        let manager = self.harness.manager();
        let runtime = manager.runtime_selection.get().unwrap().upgrade().unwrap();
        let state = runtime.get_selection_state(session_id).unwrap();
        let mut desired = state.desired;
        desired.mode_id = Some(mode.into());
        runtime
            .set_desired_runtime(SetDesiredAgentSessionRuntimeRequest {
                session_id: session_id.clone(),
                idempotency_key: format!("switch-{mode}"),
                expected_revision: state.session_revision,
                expected_selection_revision: state.selection_revision,
                desired: desired.clone(),
                interaction: RuntimeSelectionInteraction::Seamless,
            })
            .await
            .unwrap();
        wait_for(|| {
            let state = runtime.get_selection_state(session_id).unwrap();
            (state.status == SessionRuntimeSelectionStatus::Ready && state.effective == desired)
                .then_some(state)
        })
        .await
    }

    fn enqueue_round(&self, task: &AgentDelegation, key: &str) -> DelegationExecution {
        let manager = self.harness.manager();
        let child = task.child_session_id.as_ref().unwrap();
        let conn = manager.open_migrated().unwrap();
        let selection = AgentSessionRuntimeRepository::get_runtime_state(&conn, child)
            .unwrap()
            .unwrap()
            .effective_runtime_selection
            .unwrap();
        let operation = self.operation(&task.idempotency_key).unwrap();
        let submission = manager
            .message_submission_coordinator()
            .unwrap()
            .prepare_submission(SendAgentMessageRequest {
                session_id: child.clone(),
                message_idempotency_key: key.into(),
                desired_runtime: selection,
                text: format!("Follow-up {key}"),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: MessageProvenance::DelegatedInput {
                    actor_session_ref: VibexUseRef::session(&self.parent.id),
                    task_ref: Some(VibexUseRef::task(&task.id)),
                    operation_ref: operation.operation_ref,
                    actor_bot_id: None,
                    actor_bot_name: None,
                },
            })
            .unwrap();
        let execution = VibexUseExecutionRepository::get_by_submission(&conn, &submission)
            .unwrap()
            .unwrap();
        manager.start_execution_observer(&execution.id).unwrap();
        execution
    }

    fn enqueue_external_round(
        &self,
        actor: &VibexSessionId,
        target: &AgentSession,
        key: &str,
    ) -> DelegationExecution {
        let manager = self.harness.manager();
        let conn = manager.open_migrated().unwrap();
        let id = VibexOperationId::new();
        let now = unix_timestamp_ms();
        let operation = VibexUseOperation {
            operation_ref: VibexUseRef::operation(&id),
            id,
            authority: manager.vibex_use_authority(),
            actor_key: actor.to_string(),
            tool: "vibex_send_message".into(),
            caller_key: key.into(),
            payload_fingerprint: key.into(),
            state: VibexUseOperationState::Accepted,
            error_code: None,
            error_message: None,
            retryable: false,
            resources: Vec::new(),
            checkpoint: Default::default(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        VibexUseOperationRepository::reserve(&conn, &operation, key).unwrap();
        let submission = manager
            .message_submission_coordinator()
            .unwrap()
            .prepare_submission(SendAgentMessageRequest {
                session_id: target.id.clone(),
                message_idempotency_key: key.into(),
                desired_runtime: self.selection.clone(),
                text: "Review the external context".into(),
                attachments: Vec::new(),
                mentions: Vec::new(),
                reasoning_effort: None,
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context: None,
                provenance: MessageProvenance::DelegatedInput {
                    actor_session_ref: VibexUseRef::session(actor),
                    task_ref: None,
                    operation_ref: operation.operation_ref,
                    actor_bot_id: None,
                    actor_bot_name: None,
                },
            })
            .unwrap();
        let execution = VibexUseExecutionRepository::get_by_submission(&conn, &submission)
            .unwrap()
            .unwrap();
        manager.start_execution_observer(&execution.id).unwrap();
        execution
    }

    async fn wait_for_execution(&self, id: &VibexExecutionId) -> DelegationExecution {
        wait_for(|| {
            let execution =
                VibexUseExecutionRepository::get(&self.harness.open_migrated().unwrap(), id)
                    .unwrap()
                    .unwrap();
            execution.is_settled().then_some(execution)
        })
        .await
    }
}

#[derive(Default)]
struct PreparationBlockedProvider {
    block_next: std::sync::atomic::AtomicBool,
    prepared: tokio::sync::Notify,
    release: tokio::sync::Notify,
    prompts: Mutex<Vec<String>>,
    interrupts: AtomicUsize,
}

#[async_trait]
impl AgentProvider for PreparationBlockedProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Acp
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut capabilities = CompletingTurnProvider.capabilities();
        capabilities.interrupt = true;
        capabilities
    }

    async fn create_session(
        &self,
        _request: ProviderCreateRequest,
    ) -> VibexResult<ProviderSessionHandle> {
        unreachable!("the test harness owns runtime materialization")
    }

    async fn resume_session(&self, binding: ProviderBinding) -> VibexResult<ProviderSessionHandle> {
        Ok(ProviderSessionHandle {
            binding,
            capabilities: self.capabilities(),
        })
    }

    async fn prepare_turn_execution(
        &self,
        _handle: &ProviderSessionHandle,
        request: &ProviderTurnRequest,
    ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
        if self.block_next.swap(false, Ordering::SeqCst) {
            self.prepared.notify_one();
            self.release.notified().await;
        }
        Ok(request.execution_identity.clone())
    }

    async fn send_turn(
        &self,
        handle: ProviderSessionHandle,
        request: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult> {
        self.prompts.lock().unwrap().push(request.text.clone());
        CompletingTurnProvider.send_turn(handle, request).await
    }

    async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
        self.interrupts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

async fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(value) = read() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("durable delegation state did not reach the expected checkpoint")
}

#[tokio::test]
async fn restart_fails_an_unlinked_task_but_preserves_a_checkpointed_creation() {
    let fixture = DelegationFixture::new().await;
    let orphan_request = fixture.request("orphan");
    let orphan = fixture.reserve_task(&orphan_request);
    let request = fixture.request("recoverable");
    let recoverable = fixture.reserve_task(&request);
    let manager = fixture.harness.manager();
    let id = VibexOperationId::new();
    let now = unix_timestamp_ms();
    let operation = VibexUseOperation {
        operation_ref: VibexUseRef::operation(&id),
        id,
        authority: manager.vibex_use_authority(),
        actor_key: fixture.parent.id.to_string(),
        tool: "vibex_delegate".into(),
        caller_key: request.idempotency_key.clone(),
        payload_fingerprint: request.payload_fingerprint(),
        state: VibexUseOperationState::Accepted,
        error_code: None,
        error_message: None,
        retryable: false,
        resources: vec![VibexUseOperationResource {
            kind: "task".into(),
            reference: VibexUseRef::task(&recoverable.id),
        }],
        checkpoint: std::collections::BTreeMap::from([(
            "delegation_request".into(),
            serde_json::to_string(&request).unwrap(),
        )]),
        created_at_ms: now,
        updated_at_ms: now,
    };
    VibexUseOperationRepository::reserve(
        &manager.open_migrated().unwrap(),
        &operation,
        &operation.caller_key,
    )
    .unwrap();

    let reopened = Arc::new(AgentManager::new(&fixture.db_path).unwrap());
    assert_eq!(reopened.reconcile_agent_delegations().unwrap(), 0);
    let orphan = reopened
        .get_agent_delegation(&fixture.parent.id, &orphan.id)
        .unwrap();
    assert_eq!(orphan.phase(), DelegationTaskPhase::Failed);
    assert_eq!(
        orphan.error_code.as_deref(),
        Some("agent_delegation_child_session_missing")
    );
    let retained = reopened
        .get_agent_delegation(&fixture.parent.id, &recoverable.id)
        .unwrap();
    assert_eq!(retained.phase(), DelegationTaskPhase::Starting);
    assert!(retained.child_session_id.is_none());
    assert!(retained.error_code.is_none());
}

#[tokio::test]
async fn legacy_manager_acceptance_finishes_its_operation_and_reuses_the_same_round() {
    let fixture = DelegationFixture::new().await;
    let request = fixture.request("accepted");
    let manager = fixture.harness.manager();
    let conn = manager.open_migrated().unwrap();
    let mut root = fixture.parent.clone();
    root.id = VibexSessionId::new();
    root.title = "Team root".into();
    SessionRepository::insert(&conn, &root).unwrap();
    vibex_db::SessionOwnershipRepository::upsert(&conn, &fixture.parent.id, &root.id, None)
        .unwrap();
    let first = manager
        .create_task_delegation(request.clone())
        .await
        .unwrap();
    let operation = fixture.operation(&request.idempotency_key).unwrap();
    assert_eq!(operation.state, VibexUseOperationState::Succeeded);
    assert!(operation.state.is_terminal());
    assert!(
        VibexUseOperationRepository::list_pending(&manager.open_migrated().unwrap())
            .unwrap()
            .iter()
            .all(|pending| pending.id != operation.id)
    );
    let task = fixture.wait_for_task(&first.delegation.id).await;
    assert_eq!(task.phase(), DelegationTaskPhase::AwaitingReview);
    let mut policy = vibex_db::VibexUseBudgetRepository::policy(&conn).unwrap();
    policy.max_depth = 1;
    vibex_db::VibexUseBudgetRepository::set_policy(&conn, &policy).unwrap();
    assert_eq!(
        manager
            .create_task_delegation(fixture.request("depth-limited"))
            .await
            .unwrap_err()
            .code,
        "delegation_depth_exceeded"
    );
    let retry = manager
        .create_task_delegation(request.clone())
        .await
        .unwrap();
    assert_eq!(retry.delegation.id, first.delegation.id);
    assert_eq!(retry.child_session_id, first.child_session_id);
    assert_eq!(retry.submission_id, first.submission_id);
    assert_eq!(retry.execution_id, first.execution_id);
    for state in [AgentSessionState::Closed, AgentSessionState::Archived] {
        if state == AgentSessionState::Archived {
            SessionRepository::archive(&conn, &fixture.parent.id).unwrap();
        } else {
            SessionRepository::update_state(&conn, &fixture.parent.id, state).unwrap();
        }
        let replay = manager
            .create_task_delegation(request.clone())
            .await
            .unwrap();
        assert_eq!(replay.delegation.id, first.delegation.id);
        assert_eq!(replay.child_session_id, first.child_session_id);
        assert_eq!(replay.submission_id, first.submission_id);
        assert_eq!(replay.execution_id, first.execution_id);
    }
    assert_eq!(SessionRepository::list(&conn, true).unwrap().len(), 3);
}

#[tokio::test]
async fn a_creation_retry_keeps_its_saved_selection_after_the_parent_switches_runtime() {
    let fixture = DelegationFixture::new().await;
    let request = fixture.request("selection-retry");
    let task = fixture.reserve_task(&request);
    let manager = fixture.harness.manager();
    let gate = manager.delegation_lifecycle_lock(&task.id).unwrap();
    let guard = gate.lock().await;
    let first_manager = manager.clone();
    let first_request = request.clone();
    let first =
        tokio::spawn(async move { first_manager.create_task_delegation(first_request).await });
    let operation = wait_for(|| {
        fixture
            .operation(&request.idempotency_key)
            .filter(|operation| operation.checkpoint.contains_key("delegation_selection"))
    })
    .await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert_eq!(operation.state, VibexUseOperationState::Accepted);
    let changed = fixture.switch_mode(&fixture.parent.id, "plan").await;
    assert_ne!(changed.effective, fixture.selection);
    drop(guard);

    let resumed = manager
        .create_task_delegation(request.clone())
        .await
        .unwrap();
    let submission =
        MessageSubmissionRepository::get(&manager.open_migrated().unwrap(), &resumed.submission_id)
            .unwrap()
            .unwrap();
    assert_eq!(submission.desired_runtime_selection, fixture.selection);
    assert_eq!(resumed.delegation.id, task.id);
    assert_eq!(
        fixture.operation(&request.idempotency_key).unwrap().id,
        operation.id
    );
    assert_eq!(
        fixture.wait_for_task(&task.id).await.phase(),
        DelegationTaskPhase::AwaitingReview
    );
    assert_eq!(
        SessionRepository::list(&manager.open_migrated().unwrap(), false)
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn cancellation_during_creation_keeps_the_fence_and_creates_no_child_or_round() {
    let fixture = DelegationFixture::new().await;
    let request = fixture.request("cancel-creation");
    let task = fixture.reserve_task(&request);
    let manager = fixture.harness.manager();
    let gate = manager.delegation_lifecycle_lock(&task.id).unwrap();
    let guard = gate.lock().await;
    let creation_manager = manager.clone();
    let creation_request = request.clone();
    let creation = tokio::spawn(async move {
        creation_manager
            .create_task_delegation(creation_request)
            .await
    });
    wait_for(|| {
        fixture
            .operation(&request.idempotency_key)
            .filter(|operation| operation.checkpoint.contains_key("delegation_selection"))
    })
    .await;
    let cancel_manager = manager.clone();
    let cancel_request = CancelAgentDelegationRequest {
        parent_session_id: fixture.parent.id.clone(),
        delegation_id: task.id.clone(),
    };
    let cancellation =
        tokio::spawn(async move { cancel_manager.cancel_agent_delegation(cancel_request).await });
    wait_for(|| {
        let current = manager
            .get_agent_delegation(&fixture.parent.id, &task.id)
            .unwrap();
        (current.phase() == DelegationTaskPhase::Cancelling).then_some(current)
    })
    .await;
    drop(guard);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), creation)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .code,
        "vibex_use_task_cancelling"
    );
    tokio::time::timeout(Duration::from_secs(5), cancellation)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let cancelled = manager
        .get_agent_delegation(&fixture.parent.id, &task.id)
        .unwrap();
    assert_eq!(cancelled.phase(), DelegationTaskPhase::Cancelled);
    assert!(cancelled.cancellation_requested_at_ms.is_some());
    assert!(cancelled.child_session_id.is_none());
    let conn = manager.open_migrated().unwrap();
    assert!(
        VibexUseExecutionRepository::list_for_task(&conn, &task.id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(SessionRepository::list(&conn, false).unwrap().len(), 1);
}

/// The card the parent reads follows the task into `awaiting_review`.
///
/// A round that ended is settled durable state, but the parent's card is a
/// second row: without a write here the reader keeps the last card it was
/// given — `progress` — and its badge says the child is still working while the
/// child's own session is idle and its rail row says completed. The card has
/// to move on the settlement itself, before any owner accepts the task.
#[tokio::test]
async fn a_settled_round_leaves_its_parent_card_finished_not_working() {
    let fixture = DelegationFixture::new().await;
    let manager = fixture.harness.manager();
    let first = manager
        .create_task_delegation(fixture.request("settled-card"))
        .await
        .unwrap();
    let task = fixture.wait_for_task(&first.delegation.id).await;
    assert_eq!(task.phase(), DelegationTaskPhase::AwaitingReview);

    let conn = manager.open_migrated().unwrap();
    // The phase and the card commit separately — the phase in the settlement's
    // transaction, the card right after it — so the assertion waits for the
    // card rather than racing the writer that draws it.
    let card = wait_for(|| {
        let card = vibex_db::TimelineRepository::latest_by_provider_correlation(
            &conn,
            &fixture.parent.id,
            task.id.as_str(),
        )
        .unwrap()?;
        let TimelinePayload::Collaboration(collaboration) = &card.payload else {
            return None;
        };
        (collaboration.status == vibex_core::ToolCallStatus::Completed).then_some(card)
    })
    .await;
    let TimelinePayload::Collaboration(collaboration) = &card.payload else {
        panic!(
            "the parent card must be a collaboration item, got {:?}",
            card.kind
        );
    };
    assert_eq!(
        collaboration.status,
        vibex_core::ToolCallStatus::Completed,
        "a round awaiting review is finished work, not work still arriving"
    );
    assert_eq!(
        collaboration.delegation_id.as_ref(),
        Some(&task.id),
        "the card has to stay addressable as this task's card"
    );

    // The acceptance that follows settles the task again; it must not put the
    // card back into a working state, and the finished phase keeps it.
    let accepted = vibex_db::finish_delegation_task(
        &mut manager.open_migrated().unwrap(),
        &task.id,
        Some(task.revision),
        true,
        Some("Accepted after review"),
    )
    .unwrap();
    assert_eq!(accepted.phase(), DelegationTaskPhase::Completed);
    manager.sync_agent_delegation_card(&task.id).unwrap();
    let conn = manager.open_migrated().unwrap();
    let card = vibex_db::TimelineRepository::latest_by_provider_correlation(
        &conn,
        &fixture.parent.id,
        task.id.as_str(),
    )
    .unwrap()
    .unwrap();
    let TimelinePayload::Collaboration(collaboration) = &card.payload else {
        panic!("the parent card must be a collaboration item");
    };
    assert_eq!(
        collaboration.status,
        vibex_core::ToolCallStatus::Completed,
        "acceptance keeps the card finished"
    );
    assert!(
        collaboration.summary.contains("Accepted after review"),
        "the acceptance summary is the accepted card's own text: {}",
        collaboration.summary
    );
    assert!(
        manager
            .sync_agent_delegation_card(&task.id)
            .unwrap()
            .is_none(),
        "a card that already states the phase is not rewritten on every pass"
    );
}

#[tokio::test]
async fn dispatch_records_effective_runtime_without_overwriting_the_controller_revision() {
    let fixture = DelegationFixture::new().await;
    let manager = fixture.harness.manager();
    let first = manager
        .create_task_delegation(fixture.request("runtime-proof"))
        .await
        .unwrap();
    let task = fixture.wait_for_task(&first.delegation.id).await;
    let child = task.child_session_id.as_ref().unwrap();
    let controller = SessionControllerRepository::get(&manager.open_migrated().unwrap(), child)
        .unwrap()
        .unwrap();
    fixture.switch_mode(child, "review").await;
    let selected = fixture.switch_mode(child, "build").await;
    assert_ne!(selected.selection_revision as u64, controller.revision);
    let round = fixture.enqueue_round(&task, "proved-followup");
    let completed = fixture.wait_for_execution(&round.id).await;
    assert_eq!(completed.outcome, ExecutionOutcome::Completed);
    assert_eq!(
        completed.runtime_selection_revision,
        selected.selection_revision as u64
    );
    let projected = fixture.wait_for_task(&task.id).await;
    assert_eq!(projected.controller_revision, controller.revision);
    assert_eq!(
        projected
            .effective_runtime
            .as_ref()
            .unwrap()
            .mode_id
            .as_deref(),
        Some("build")
    );
    assert_eq!(projected.requested_runtime.as_ref().unwrap().mode_id, None);
    assert_eq!(
        SessionControllerRepository::get(&manager.open_migrated().unwrap(), child)
            .unwrap()
            .unwrap()
            .revision,
        controller.revision
    );
}

#[tokio::test]
async fn deadline_cancellation_settles_every_queued_round_without_dispatching_it() {
    let fixture = DelegationFixture::new().await;
    let manager = fixture.harness.manager();
    let first = manager
        .create_task_delegation(fixture.request("deadline-rounds"))
        .await
        .unwrap();
    let task = fixture.wait_for_task(&first.delegation.id).await;
    let coordinator = manager.message_submission_coordinator().unwrap();
    let guard = coordinator
        .pause_session_dispatch(task.child_session_id.as_ref().unwrap())
        .await
        .unwrap();
    let queued = [
        fixture.enqueue_round(&task, "queued-one"),
        fixture.enqueue_round(&task, "queued-two"),
    ];
    let deadline = vibex_db::VibexUseBudgetRepository::task_deadline(
        &manager.open_migrated().unwrap(),
        &task.id,
    )
    .unwrap()
    .unwrap();
    let maintenance_manager = manager.clone();
    let maintenance = tokio::spawn(async move {
        maintenance_manager
            .enforce_delegation_deadlines(deadline)
            .await
    });
    wait_for(|| {
        let current = manager
            .get_agent_delegation(&fixture.parent.id, &task.id)
            .unwrap();
        current
            .cancellation_requested_at_ms
            .is_some()
            .then_some(current)
    })
    .await;
    drop(guard);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), maintenance)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        1
    );
    for round in queued {
        let execution = fixture.wait_for_execution(&round.id).await;
        assert_eq!(execution.outcome, ExecutionOutcome::Cancelled);
        let submission = MessageSubmissionRepository::get(
            &manager.open_migrated().unwrap(),
            &round.submission_id,
        )
        .unwrap()
        .unwrap();
        assert_eq!(submission.status, MessageSubmissionStatus::Cancelled);
        assert!(submission.dispatched_at_ms.is_none());
    }
    let cancelled = manager
        .get_agent_delegation(&fixture.parent.id, &task.id)
        .unwrap();
    assert_eq!(cancelled.phase(), DelegationTaskPhase::Cancelled);
    assert!(
        SessionControllerRepository::get(
            &manager.open_migrated().unwrap(),
            task.child_session_id.as_ref().unwrap(),
        )
        .unwrap()
        .unwrap()
        .owner_task_id
        .is_none()
    );
}

#[tokio::test]
async fn cascade_cancels_taskless_external_work_while_single_task_cancellation_preserves_it() {
    for cascade in [false, true] {
        let fixture = DelegationFixture::new().await;
        let manager = fixture.harness.manager();
        let first = manager
            .create_task_delegation(fixture.request("external-work"))
            .await
            .unwrap();
        let task = fixture.wait_for_task(&first.delegation.id).await;
        let child = task.child_session_id.as_ref().unwrap();
        let external = manager
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: fixture.selection.clone(),
                workspace_root: fixture.parent.workspace_root.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Independent external session".into()),
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        let mut conn = manager.open_migrated().unwrap();
        SessionGrantRepository::grant(&conn, child, &external.id, "controlled", "human:local")
            .unwrap();
        assert!(
            vibex_db::SessionOwnershipRepository::parent_of(&conn, &external.id)
                .unwrap()
                .is_none()
        );
        let coordinator = manager.message_submission_coordinator().unwrap();
        let guard = coordinator
            .pause_session_dispatch(&external.id)
            .await
            .unwrap();
        let queued = fixture.enqueue_external_round(child, &external, "external-round");
        assert!(queued.task_ref.is_none());
        assert_eq!(queued.outcome, ExecutionOutcome::Queued);

        // The runtime service captures the cascade before asking the manager
        // to stop each affected task. The external session has no navigation
        // edge or task of its own, so only its durable work origin connects it.
        vibex_db::request_delegation_tree_cancellation(&mut conn, &task.id, cascade).unwrap();
        assert_eq!(
            VibexUseCancellationRepository::executions_for_task(&conn, &task.id)
                .unwrap()
                .iter()
                .any(|execution| execution.id == queued.id),
            cascade
        );
        let cancel_manager = manager.clone();
        let cancel_request = CancelAgentDelegationRequest {
            parent_session_id: fixture.parent.id.clone(),
            delegation_id: task.id.clone(),
        };
        let cancellation =
            tokio::spawn(
                async move { cancel_manager.cancel_agent_delegation(cancel_request).await },
            );
        drop(guard);
        tokio::time::timeout(Duration::from_secs(5), cancellation)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let execution = fixture.wait_for_execution(&queued.id).await;
        let submission = MessageSubmissionRepository::get(&conn, &queued.submission_id)
            .unwrap()
            .unwrap();
        if cascade {
            assert_eq!(execution.outcome, ExecutionOutcome::Cancelled);
            assert_eq!(submission.status, MessageSubmissionStatus::Cancelled);
            assert!(submission.dispatched_at_ms.is_none());
        } else {
            assert_eq!(execution.outcome, ExecutionOutcome::Completed);
            assert_eq!(submission.status, MessageSubmissionStatus::Completed);
            assert!(submission.dispatched_at_ms.is_some());
        }
        assert_eq!(
            fixture.wait_for_task(&task.id).await.phase(),
            DelegationTaskPhase::Cancelled
        );
    }
}

#[tokio::test]
async fn an_interrupt_during_provider_preparation_stops_only_that_round_and_keeps_the_task_usable()
{
    for policy in [
        DelegationCompletionPolicy::OwnerReview,
        DelegationCompletionPolicy::SingleTurnLegacy,
    ] {
        let provider = Arc::new(PreparationBlockedProvider::default());
        let fixture = DelegationFixture::with_provider(provider.clone()).await;
        let manager = fixture.harness.manager();
        provider.block_next.store(true, Ordering::SeqCst);
        let mut request = fixture.request("interrupt-preparation");
        request.completion_policy = policy;
        let first = manager.create_task_delegation(request).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), provider.prepared.notified())
            .await
            .unwrap();
        let task = manager
            .get_agent_delegation(&fixture.parent.id, &first.delegation.id)
            .unwrap();
        let child = task.child_session_id.as_ref().unwrap();
        let controller = SessionControllerRepository::get(&manager.open_migrated().unwrap(), child)
            .unwrap()
            .unwrap();
        let already_queued = (policy == DelegationCompletionPolicy::OwnerReview)
            .then(|| fixture.enqueue_round(&task, "queued-before-interrupt"));
        tokio::time::timeout(
            Duration::from_secs(5),
            manager.interrupt_execution(&first.execution_id),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(provider.interrupts.load(Ordering::SeqCst), 1);
        assert!(provider.prompts.lock().unwrap().is_empty());
        assert!(
            VibexUseInterruptRepository::is_requested(
                &manager.open_migrated().unwrap(),
                &first.execution_id,
            )
            .unwrap()
        );
        let coordinator = manager.message_submission_coordinator().unwrap();
        let pause = coordinator.pause_session_dispatch(child).await.unwrap();
        provider.release.notify_one();
        let interrupted = fixture.wait_for_execution(&first.execution_id).await;
        assert_eq!(interrupted.outcome, ExecutionOutcome::Cancelled);
        assert_eq!(interrupted.stop_reason.as_deref(), Some("interrupted"));
        assert!(provider.prompts.lock().unwrap().is_empty());
        let retained = manager
            .get_agent_delegation(&fixture.parent.id, &task.id)
            .unwrap();
        assert_eq!(retained.phase(), DelegationTaskPhase::Active);
        assert!(retained.cancellation_requested_at_ms.is_none());
        assert_eq!(retained.controller_revision, controller.revision);
        assert_eq!(
            SessionControllerRepository::get(&manager.open_migrated().unwrap(), child)
                .unwrap()
                .unwrap()
                .owner_task_id,
            Some(task.id.clone())
        );
        let follow_up = fixture.enqueue_round(&retained, "accepted-after-interrupt");
        for execution in already_queued.iter().chain(std::iter::once(&follow_up)) {
            let submission = MessageSubmissionRepository::get(
                &manager.open_migrated().unwrap(),
                &execution.submission_id,
            )
            .unwrap()
            .unwrap();
            assert!(!submission.status.is_terminal());
            assert!(submission.dispatched_at_ms.is_none());
        }
        drop(pause);
        for execution in already_queued.iter().chain(std::iter::once(&follow_up)) {
            assert_eq!(
                fixture.wait_for_execution(&execution.id).await.outcome,
                ExecutionOutcome::Completed
            );
        }
        assert_eq!(
            provider.prompts.lock().unwrap().len(),
            1 + usize::from(already_queued.is_some())
        );
        manager
            .interrupt_execution(&first.execution_id)
            .await
            .unwrap();
        assert_eq!(provider.interrupts.load(Ordering::SeqCst), 1);
    }
}

/// Cancelling a task takes its child's approval cards with it.
///
/// A card raised by the child is a question the child asked its own provider.
/// The provider interrupt only silences the process: the durable row stays
/// `Pending`, and an ACP card carries no deadline for the expiry sweep to
/// reclaim. Left behind, the card stays clickable and a late approval runs the
/// work the stop was meant to prevent.
#[tokio::test]
async fn cancelling_a_task_clears_the_child_approval_cards_it_left_open() {
    let fixture = DelegationFixture::new().await;
    let manager = fixture.harness.manager();
    let first = manager
        .create_task_delegation(fixture.request("cancel-open-card"))
        .await
        .unwrap();
    let task = fixture.wait_for_task(&first.delegation.id).await;
    let child = task.child_session_id.clone().unwrap();

    let card = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: child.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: Some("acp-card-during-cancel".to_string()),
        risk_category: PermissionRiskCategory::Command,
        title: "Agent wants to run a command".to_string(),
        details: Vec::new(),
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    manager
        .record_permission_request(card.clone())
        .await
        .unwrap();

    manager
        .cancel_agent_delegation(CancelAgentDelegationRequest {
            parent_session_id: fixture.parent.id.clone(),
            delegation_id: task.id.clone(),
        })
        .await
        .unwrap();

    let conn = manager.open_migrated().unwrap();
    assert_eq!(
        PermissionRepository::get_request(&conn, &card.id)
            .unwrap()
            .unwrap()
            .status,
        PermissionRequestStatus::Denied,
        "the stop has to close the card it orphaned"
    );
    assert!(
        PermissionRepository::pending_for_session(&conn, &child)
            .unwrap()
            .is_empty(),
        "no card may stay pending after the task was cancelled"
    );
}

/// A late approval of a cancelled task is refused instead of executed.
///
/// The card can outlive the stop on a surface that had not repainted yet, or on
/// a client that queued the click before the cancel arrived. Accepting it would
/// run the work in a task the ledger already calls cancelled, which is the one
/// disagreement the parent can never reconcile.
#[tokio::test]
async fn a_late_approval_of_a_cancelled_task_is_refused() {
    let fixture = DelegationFixture::new().await;
    let manager = fixture.harness.manager();
    let first = manager
        .create_task_delegation(fixture.request("late-approval"))
        .await
        .unwrap();
    let task = fixture.wait_for_task(&first.delegation.id).await;
    let child = task.child_session_id.clone().unwrap();

    let card = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: child.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: Some("acp-late-approval".to_string()),
        risk_category: PermissionRiskCategory::Command,
        title: "Agent wants to run a command".to_string(),
        details: Vec::new(),
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    manager
        .record_permission_request(card.clone())
        .await
        .unwrap();

    manager
        .cancel_agent_delegation(CancelAgentDelegationRequest {
            parent_session_id: fixture.parent.id.clone(),
            delegation_id: task.id.clone(),
        })
        .await
        .unwrap();

    let resolution = PermissionResolution {
        request_id: card.id.clone(),
        session_id: child.clone(),
        response: PermissionResponseKind::Approve,
        responder_device_id: None,
        provider_resolution_id: None,
        note: None,
        resolved_at_ms: unix_timestamp_ms(),
        responder: Some(vibex_core::ApprovalResponder::Human),
    };
    let error = manager
        .resolve_permission(ResolvePermissionRequest {
            session_id: child.clone(),
            request_id: card.id.clone(),
            resolution,
        })
        .await
        .expect_err("a cancelled task must not accept an approval");
    assert_eq!(error.code, "task_cancelled_before_approval");
    assert_eq!(
        error
            .diagnostics
            .iter()
            .find(|entry| entry.key == "taskId")
            .map(|entry| entry.value.as_str()),
        Some(task.id.as_str())
    );

    let conn = manager.open_migrated().unwrap();
    assert_eq!(
        PermissionRepository::get_request(&conn, &card.id)
            .unwrap()
            .unwrap()
            .status,
        PermissionRequestStatus::Denied,
        "the refused approval must not overwrite the stop's own resolution"
    );
}

/// A parent Agent answers its child's card, and the record names the parent.
///
/// The child inherited the parent's sandbox and tools, so approving is not a
/// widening of authority. What it must not do is look like the reader approved
/// it: the resolution carries the responder, so an audit reader can tell who
/// answered. This is the whole point of the two-level approval — a child that
/// stops for a routine command should not need a person, and a person reading
/// the transcript later should still be able to see that.
#[tokio::test]
async fn a_parent_agent_answers_its_childs_card_and_the_record_names_it() {
    let fixture = DelegationFixture::with_provider(Arc::new(PermissionResolvingProvider)).await;
    let manager = fixture.harness.manager();
    let first = manager
        .create_task_delegation(fixture.request("parent-answers"))
        .await
        .unwrap();
    let task = fixture.wait_for_task(&first.delegation.id).await;
    let child = task.child_session_id.clone().unwrap();
    let card = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: child.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: Some("acp-command".to_string()),
        risk_category: PermissionRiskCategory::Command,
        title: "Run the test suite".to_string(),
        details: Vec::new(),
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    manager
        .record_permission_request(card.clone())
        .await
        .unwrap();

    let resolution = PermissionResolution {
        request_id: card.id.clone(),
        session_id: child.clone(),
        response: PermissionResponseKind::Approve,
        responder_device_id: None,
        provider_resolution_id: None,
        note: Some("the suite is the task".to_string()),
        resolved_at_ms: unix_timestamp_ms(),
        responder: Some(vibex_core::ApprovalResponder::ParentAgent {
            session_id: fixture.parent.id.clone(),
            task_id: task.id.clone(),
        }),
    };
    manager
        .resolve_permission(ResolvePermissionRequest {
            session_id: child.clone(),
            request_id: card.id.clone(),
            resolution,
        })
        .await
        .expect("the owning Agent may answer its child");

    let conn = manager.open_migrated().unwrap();
    assert_eq!(
        PermissionRepository::get_request(&conn, &card.id)
            .unwrap()
            .unwrap()
            .status,
        PermissionRequestStatus::Approved
    );
    // The timeline is where an audit reader looks, so the responder has to
    // survive the round trip through the payload.
    let recorded = TimelineRepository::fetch_after(&conn, &child, None, 200)
        .unwrap()
        .items
        .into_iter()
        .find_map(|item| match item.payload {
            vibex_core::TimelinePayload::PermissionResolution(resolution) => Some(resolution),
            _ => None,
        })
        .expect("the answer is recorded on the timeline");
    match recorded.responder {
        Some(vibex_core::ApprovalResponder::ParentAgent {
            session_id,
            task_id,
        }) => {
            assert_eq!(session_id, fixture.parent.id);
            assert_eq!(task_id, task.id);
        }
        other => panic!("expected the parent to be named, got {other:?}"),
    }
}

/// Active child progress slides the delegation inactivity deadline forward so a
/// long-running worker is not falsely cancelled at the 60-minute wall-clock mark,
/// whereas a genuinely inactive task past its deadline still cancels cleanly.
#[tokio::test]
async fn active_long_running_delegation_survives_past_initial_deadline_on_activity() {
    let provider = Arc::new(PreparationBlockedProvider::default());
    provider.block_next.store(true, Ordering::SeqCst);
    let fixture = DelegationFixture::with_provider(provider.clone()).await;
    let manager = fixture.harness.manager();

    let created = manager
        .create_task_delegation(fixture.request("long-running-active"))
        .await
        .unwrap();
    provider.prepared.notified().await;

    let now = unix_timestamp_ms();
    let original_wall_clock_deadline = now + 5_000;
    {
        let conn = manager.open_migrated().unwrap();
        conn.execute(
            "UPDATE vibex_use_task_limits SET deadline_at_ms = ?2 WHERE task_id = ?1",
            rusqlite::params![created.delegation.id.as_str(), original_wall_clock_deadline],
        )
        .unwrap();

        // Live provider event on the child session represents ongoing work.
        let mut conn = manager.open_migrated().unwrap();
        manager
            .append_provider_event(
                &mut conn,
                &created.child_session_id,
                ProviderEvent {
                    source: TimelineSource::Agent,
                    payload: TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                        tool_call_id: "tool_progress_1".into(),
                        tool_name: "cargo_test".into(),
                        status: vibex_core::ToolCallStatus::Progress,
                        summary: "Running targeted suite".into(),
                        input_summary: None,
                        output_summary: None,
                        raw_extension: None,
                    }),
                    provider_correlation_id: Some("tool_progress_1".into()),
                    session_title: None,
                    redaction_state: TimelineRedactionState::None,
                },
                0,
                None,
            )
            .unwrap();
    }

    let renewed_deadline = vibex_db::VibexUseBudgetRepository::task_deadline(
        &manager.open_migrated().unwrap(),
        &created.delegation.id,
    )
    .unwrap()
    .unwrap();
    assert!(
        renewed_deadline > original_wall_clock_deadline + 60_000,
        "live child activity must slide the inactivity deadline well past the original wall-clock limit"
    );

    // Enforcing deadlines past the original 60m creation wall-clock mark must
    // NOT cancel the actively progressing task.
    let cancelled_count = manager
        .enforce_delegation_deadlines(original_wall_clock_deadline + 10_000)
        .await
        .unwrap();
    assert_eq!(cancelled_count, 0);
    let active = manager
        .get_agent_delegation(&fixture.parent.id, &created.delegation.id)
        .unwrap();
    assert_eq!(active.phase(), DelegationTaskPhase::Active);
    assert!(active.cancellation_requested_at_ms.is_none());

    // Release the provider turn and confirm the delegation finishes normally.
    provider.release.notify_one();
    let finished = fixture.wait_for_task(&created.delegation.id).await;
    assert_eq!(finished.phase(), DelegationTaskPhase::AwaitingReview);

    // Contrast: a genuinely inactive task past its deadline still cancels cleanly.
    let stale_now = renewed_deadline + 60_000;
    let expired_count = manager
        .enforce_delegation_deadlines(stale_now)
        .await
        .unwrap();
    assert!(expired_count >= 1);
    let cancelled = manager
        .get_agent_delegation(&fixture.parent.id, &created.delegation.id)
        .unwrap();
    assert_eq!(cancelled.phase(), DelegationTaskPhase::Cancelled);
}

/// If a task enters `Cancelling` while an execution is still open, and the
/// underlying durable `MessageSubmission` reaches a terminal state (e.g. the
/// child Agent finishes and goes idle after an interrupt did not stop it or an
/// observer detached), both cancellation settlement and startup reconciliation
/// settle the execution and transition the task to `Cancelled` instead of
/// leaving it wedged in `Cancelling` forever.
#[tokio::test]
async fn cancelling_task_reconciles_to_cancelled_when_execution_submission_finishes() {
    let fixture = DelegationFixture::new().await;
    let manager = fixture.harness.manager();

    // Helper: create a wedged state where a task is `Cancelling`, its captured
    // `DelegationExecution` is still `Running`, and the underlying durable
    // `MessageSubmission` already finished (`Completed`).
    let seed_wedged_cancelling = |key: &str| {
        let mut conn = manager.open_migrated().unwrap();
        let child = AgentSession {
            id: VibexSessionId::new(),
            title: format!("Wedged child {key}"),
            ..fixture.parent.clone()
        };
        SessionRepository::insert(&conn, &child).unwrap();
        let mut task = AgentDelegation::single_turn_legacy(
            fixture.parent.id.clone(),
            key,
            "Long worker",
            "Complete work",
            Some(child.agent_id.clone()),
            AgentDelegationStatus::Running,
            unix_timestamp_ms(),
        );
        task.child_session_id = Some(child.id.clone());
        task.root_session_id = Some(fixture.parent.id.clone());
        let task = match AgentDelegationRepository::reserve_or_get(&mut conn, &task, 16).unwrap() {
            AgentDelegationReservation::Claimed(task)
            | AgentDelegationReservation::Existing(task) => task,
        };
        vibex_db::SessionOwnershipRepository::upsert(&conn, &child.id, &fixture.parent.id, Some(&task.id))
            .unwrap();
        let op_id = VibexOperationId::new();
        let now = unix_timestamp_ms();
        let op = VibexUseOperation {
            operation_ref: VibexUseRef::operation(&op_id),
            id: op_id,
            authority: manager.vibex_use_authority(),
            actor_key: fixture.parent.id.to_string(),
            tool: "vibex_delegate".into(),
            caller_key: format!("op-{key}"),
            payload_fingerprint: format!("fp-{key}"),
            state: VibexUseOperationState::Succeeded,
            error_code: None,
            error_message: None,
            retryable: false,
            resources: Vec::new(),
            checkpoint: Default::default(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        VibexUseOperationRepository::reserve(&conn, &op, &op.caller_key).unwrap();
        let request = SendAgentMessageRequest {
            session_id: child.id.clone(),
            message_idempotency_key: format!("msg-{key}"),
            desired_runtime: fixture.selection.clone(),
            text: "Finish the task".into(),
            attachments: Vec::new(),
            mentions: Vec::new(),
            reasoning_effort: None,
            correlation_id: None,
            delivery: UserMessageDelivery::Prompt,
            prompt_context: None,
            provenance: MessageProvenance::DelegatedInput {
                actor_session_ref: VibexUseRef::session(&fixture.parent.id),
                task_ref: Some(VibexUseRef::task(&task.id)),
                operation_ref: op.operation_ref,
                actor_bot_id: None,
                actor_bot_name: None,
            },
        };
        let submission =
            MessageSubmissionRepository::enqueue(&mut conn, MessageSubmissionId::new(), &request)
                .unwrap();
        MessageSubmissionRepository::advance_status(
            &conn,
            &submission.submission_id,
            vibex_core::MessageSubmissionStatus::AwaitingRuntime,
            vibex_core::MessageSubmissionStatus::ReadyToDispatch,
        )
        .unwrap();
        MessageSubmissionRepository::mark_about_to_prompt(&conn, &submission.submission_id)
            .unwrap();
        let execution =
            VibexUseExecutionRepository::get_by_submission(&conn, &submission.submission_id)
                .unwrap()
                .unwrap();
        assert_eq!(execution.outcome, ExecutionOutcome::Running);

        // Request cancellation while the execution is still running (captures it).
        vibex_db::request_delegation_tree_cancellation(&mut conn, &task.id, true).unwrap();
        assert_eq!(
            AgentDelegationRepository::get(&conn, &task.id)
                .unwrap()
                .unwrap()
                .phase(),
            DelegationTaskPhase::Cancelling
        );

        // Underlying child finishes cleanly and goes Idle, marking its durable
        // MessageSubmission Completed while the execution row stayed Running.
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
            MessageSubmissionRepository::advance_status(&conn, &submission.submission_id, from, to)
                .unwrap();
        }
        (task.id, execution.id)
    };

    // Path A: live cancellation / maintenance retry reconciles and closes the task.
    let (live_task_id, live_execution_id) = seed_wedged_cancelling("wedged-live");
    let settled_live = manager
        .cancel_agent_delegation(CancelAgentDelegationRequest {
            parent_session_id: fixture.parent.id.clone(),
            delegation_id: live_task_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(settled_live.phase(), DelegationTaskPhase::Cancelled);
    let live_exec =
        VibexUseExecutionRepository::get(&manager.open_migrated().unwrap(), &live_execution_id)
            .unwrap()
            .unwrap();
    assert!(live_exec.is_settled());
    assert_eq!(live_exec.outcome, ExecutionOutcome::Cancelled);

    // Path B: startup reconciliation heals any wedged Cancelling task on restart.
    let (restart_task_id, restart_execution_id) = seed_wedged_cancelling("wedged-restart");
    let reopened = Arc::new(AgentManager::new(&fixture.db_path).unwrap());
    reopened.reconcile_agent_delegations().unwrap();
    let settled_restart = reopened
        .get_agent_delegation(&fixture.parent.id, &restart_task_id)
        .unwrap();
    assert_eq!(settled_restart.phase(), DelegationTaskPhase::Cancelled);
    let restart_exec =
        VibexUseExecutionRepository::get(&reopened.open_migrated().unwrap(), &restart_execution_id)
            .unwrap()
            .unwrap();
    assert!(restart_exec.is_settled());
    assert_eq!(restart_exec.outcome, ExecutionOutcome::Cancelled);
}

/// Provider whose turn stays in flight until interrupted or released, recording
/// the exact ordering of `interrupt` vs `resolve_permission` callbacks and
/// optionally granting `interrupt` only through `capabilities_for_auth_source`
/// (mirroring route-group / agent-account sessions with no `provider_profile_id`).
struct PendingSwitchDelegationProvider {
    auth_source_only_capabilities: bool,
    turn_started: tokio::sync::Notify,
    release: tokio::sync::Notify,
    interrupts: AtomicUsize,
    permission_resolutions: Mutex<Vec<PermissionResponseKind>>,
    callback_order: Mutex<Vec<&'static str>>,
}

impl PendingSwitchDelegationProvider {
    fn new(auth_source_only_capabilities: bool) -> Self {
        Self {
            auth_source_only_capabilities,
            turn_started: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            interrupts: AtomicUsize::new(0),
            permission_resolutions: Mutex::new(Vec::new()),
            callback_order: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl AgentProvider for PendingSwitchDelegationProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Acp
    }

    fn capabilities(&self) -> ProviderCapabilities {
        let mut capabilities = CompletingTurnProvider.capabilities();
        if !self.auth_source_only_capabilities {
            capabilities.interrupt = true;
            capabilities.permission_requests = true;
        }
        capabilities
    }

    fn capabilities_for_profile(
        &self,
        provider_profile_id: Option<&ProviderProfileId>,
    ) -> ProviderCapabilities {
        let mut capabilities = CompletingTurnProvider.capabilities();
        if !self.auth_source_only_capabilities || provider_profile_id.is_some() {
            capabilities.interrupt = true;
            capabilities.permission_requests = true;
        }
        capabilities
    }

    fn capabilities_for_auth_source(
        &self,
        agent_id: Option<&AgentId>,
        _auth_source: &vibex_core::RuntimeAuthSource,
    ) -> ProviderCapabilities {
        assert!(
            agent_id.is_some(),
            "interrupt path must forward agent_id when resolving auth-source capabilities"
        );
        let mut capabilities = CompletingTurnProvider.capabilities();
        capabilities.interrupt = true;
        capabilities.permission_requests = true;
        capabilities
    }

    async fn create_session(
        &self,
        _request: ProviderCreateRequest,
    ) -> VibexResult<ProviderSessionHandle> {
        unreachable!("the test harness owns runtime materialization")
    }

    async fn resume_session(&self, binding: ProviderBinding) -> VibexResult<ProviderSessionHandle> {
        Ok(ProviderSessionHandle {
            binding,
            capabilities: self.capabilities(),
        })
    }

    async fn prepare_turn_execution(
        &self,
        _handle: &ProviderSessionHandle,
        request: &ProviderTurnRequest,
    ) -> VibexResult<Option<ProviderTurnExecutionIdentity>> {
        Ok(request.execution_identity.clone())
    }

    async fn send_turn(
        &self,
        handle: ProviderSessionHandle,
        request: ProviderTurnRequest,
    ) -> VibexResult<ProviderTurnResult> {
        self.turn_started.notify_one();
        self.release.notified().await;
        CompletingTurnProvider.send_turn(handle, request).await
    }

    async fn interrupt(&self, _handle: ProviderSessionHandle) -> VibexResult<()> {
        self.interrupts.fetch_add(1, Ordering::SeqCst);
        self.callback_order.lock().unwrap().push("interrupt");
        self.release.notify_one();
        Ok(())
    }

    async fn resolve_permission(&self, request: ProviderPermissionResolution) -> VibexResult<()> {
        self.permission_resolutions
            .lock()
            .unwrap()
            .push(request.resolution.response);
        self.callback_order
            .lock()
            .unwrap()
            .push("resolve_permission");
        Ok(())
    }
}

fn seed_pending_mode_switch_waiting_for_idle(
    manager: &AgentManager,
    session_id: &VibexSessionId,
    new_mode: &str,
) {
    let mut conn = manager.open_migrated().unwrap();
    let state = AgentSessionRuntimeRepository::get_runtime_state(&conn, session_id)
        .unwrap()
        .expect("child session has durable runtime state");
    let effective = state
        .effective_runtime_selection
        .clone()
        .expect("child session has effective runtime selection");
    let mut desired = effective.clone();
    desired.mode_id = Some(new_mode.to_string());
    assert_ne!(
        desired, effective,
        "pending switch must move desired selection away from effective selection"
    );
    let target_adapter_id = crate::runtime_route::default_adapter_for_agent(&desired.agent_id);
    let DesiredRuntimeSwitchEnqueueResult::Enqueued(switch_record) =
        AgentSessionRuntimeRepository::enqueue_desired_switch(
            &mut conn,
            RuntimeSwitchId::new(),
            &DesiredRuntimeSwitchEnqueueRequest {
                session_id: session_id.clone(),
                idempotency_key: format!("pending-mode-switch-{new_mode}"),
                expected_revision: state.revision,
                expected_selection_revision: state.selection_revision,
                target_binding_id: RuntimeBindingId::new(),
                target_adapter_id,
                target_auth_source_revision: 1,
                desired: desired.clone(),
                requested_policy: RuntimeSwitchPolicy::Automatic,
                active_work_policy: RuntimeSwitchActiveWorkPolicy::default(),
                requested_session_config: RuntimeSwitchCoordinator::encode_requested_config(
                    &desired, None,
                )
                .unwrap(),
            },
        )
        .unwrap()
    else {
        panic!("mode change while turn is running must enqueue a pending switch");
    };
    assert_eq!(
        RuntimeSwitchRepository::claim_requested(&mut conn, &switch_record.switch_id).unwrap(),
        RequestedSwitchClaimOutcome::Claimed
    );
    RuntimeSwitchRepository::advance_status(
        &conn,
        &switch_record.switch_id,
        RuntimeSwitchStatus::Reserved,
        RuntimeSwitchStatus::WaitingForIdle,
    )
    .unwrap();
    let updated = AgentSessionRuntimeRepository::get_runtime_state(&conn, session_id)
        .unwrap()
        .unwrap();
    assert_eq!(updated.desired_runtime_selection.as_ref(), Some(&desired));
    assert_eq!(
        updated.effective_runtime_selection.as_ref(),
        Some(&effective)
    );
    assert_eq!(
        updated.runtime_selection_status,
        Some(SessionRuntimeSelectionStatus::WaitingForCurrentWork)
    );
    assert_eq!(updated.pending_switch_id, Some(switch_record.switch_id));
}

/// Cancelling a delegated task whose child has a pending mode switch (waiting
/// for idle) and an open permission card must still send `provider.interrupt()`
/// against the committed running binding before draining the abandoned card,
/// instead of failing with `session_runtime_not_ready`.
#[tokio::test]
async fn cancelling_delegated_execution_with_pending_runtime_switch_invokes_provider_interrupt() {
    let provider = Arc::new(PendingSwitchDelegationProvider::new(false));
    let fixture = DelegationFixture::with_provider(provider.clone()).await;
    let manager = fixture.harness.manager();

    let mut request = fixture.request("cancel-during-pending-switch");
    request.mode_id = Some("auto_edit".into());
    let created = manager.create_task_delegation(request).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), provider.turn_started.notified())
        .await
        .expect("delegated turn should reach send_turn");

    let child_id = created.child_session_id.clone();
    let card = PermissionRequest {
        id: vibex_core::RequestId::new(),
        session_id: child_id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: Some("acp-card-pending-switch".to_string()),
        risk_category: PermissionRiskCategory::Command,
        title: "Agent wants to run a command".to_string(),
        details: Vec::new(),
        allowed_responses: vec![
            PermissionResponseKind::Approve,
            PermissionResponseKind::Deny,
        ],
        response_options: Vec::new(),
        status: PermissionRequestStatus::Pending,
        requested_at_ms: unix_timestamp_ms(),
        expires_at_ms: None,
    };
    manager
        .record_permission_request(card.clone())
        .await
        .unwrap();

    // Simulate the user switching the child's mode (auto_edit -> yolo) while
    // the delegated turn is running and parked on the approval card.
    seed_pending_mode_switch_waiting_for_idle(&manager, &child_id, "yolo");
    {
        let conn = manager.open_migrated().unwrap();
        let child_session = SessionRepository::get(&conn, &child_id).unwrap().unwrap();
        let gate_error = manager
            .durable_session_execution(&conn, &child_session)
            .expect_err("prompt-admission gate must still reject while switch is pending");
        assert_eq!(gate_error.code, "session_runtime_not_ready");
    }

    let cancelled = manager
        .cancel_agent_delegation(CancelAgentDelegationRequest {
            parent_session_id: fixture.parent.id.clone(),
            delegation_id: created.delegation.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(cancelled.phase(), DelegationTaskPhase::Cancelled);
    assert_ne!(
        cancelled.error_code.as_deref(),
        Some("session_runtime_not_ready"),
        "cancellation must not trip the prompt-admission gate on a pending switch"
    );
    assert_eq!(
        provider.interrupts.load(Ordering::SeqCst),
        1,
        "provider.interrupt() must be invoked even when a runtime switch is pending"
    );
    assert_eq!(
        provider.permission_resolutions.lock().unwrap().as_slice(),
        &[PermissionResponseKind::Deny],
        "the parked permission card must still be drained with Deny"
    );
    assert_eq!(
        provider.callback_order.lock().unwrap().as_slice(),
        &["interrupt", "resolve_permission"],
        "provider.interrupt() must precede draining the abandoned permission card"
    );

    let conn = manager.open_migrated().unwrap();
    assert_eq!(
        PermissionRepository::get_request(&conn, &card.id)
            .unwrap()
            .unwrap()
            .status,
        PermissionRequestStatus::Denied
    );
}

/// Interrupting a running delegated execution via `interrupt_execution` must
/// succeed while a runtime switch is pending AND resolve interrupt capabilities
/// via `capabilities_for_auth_source` when the selection has no
/// `provider_profile_id` (such as `AgentAccount` or route-group sessions).
#[tokio::test]
async fn interrupting_delegated_execution_with_pending_switch_and_auth_source_invokes_interrupt() {
    let provider = Arc::new(PendingSwitchDelegationProvider::new(true));
    let fixture = DelegationFixture::with_provider(provider.clone()).await;
    let manager = fixture.harness.manager();

    let auth_context = vibex_db::AgentAuthContextRepository::ensure_default(
        &manager.open_migrated().unwrap(),
        &fixture.parent.agent_id,
    )
    .unwrap();
    let mut child_selection = fixture.selection.clone();
    child_selection.auth_source = vibex_core::RuntimeAuthSource::agent_account(auth_context.id);
    child_selection.mode_id = Some("auto_edit".into());
    assert!(
        child_selection.provider_profile_id().is_none(),
        "test must exercise an auth source without a provider_profile_id"
    );

    let mut request = fixture.request("interrupt-during-pending-switch");
    request.runtime_selection = Some(child_selection);
    let created = manager.create_task_delegation(request).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), provider.turn_started.notified())
        .await
        .expect("delegated turn should reach send_turn");

    seed_pending_mode_switch_waiting_for_idle(&manager, &created.child_session_id, "yolo");

    manager
        .interrupt_execution(&created.execution_id)
        .await
        .expect(
            "interrupt_execution must resolve the committed binding and auth-source capabilities",
        );
    assert_eq!(
        provider.interrupts.load(Ordering::SeqCst),
        1,
        "provider.interrupt() must be invoked for the captured execution"
    );
    let settled = fixture.wait_for_execution(&created.execution_id).await;
    assert_eq!(settled.outcome, ExecutionOutcome::Cancelled);
}
