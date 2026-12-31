use super::*;
use vibex_db::VibexUseInterruptRepository;

impl AgentManager {
    /// Interrupts one durable execution. Its task and other queued inputs stay
    /// available. Retrying this identity never selects a successor round.
    pub async fn interrupt_execution(
        self: &Arc<Self>,
        execution_id: &VibexExecutionId,
    ) -> VibexResult<()> {
        let execution = VibexUseExecutionRepository::get(&*self.open_migrated()?, execution_id)?
            .ok_or_else(|| {
                VibexError::validation("vibex_use_execution_missing", "execution was not found")
            })?;
        let session_id = execution.session_ref.session_id().ok_or_else(|| {
            VibexError::storage(
                "vibex_use_execution_session_invalid",
                "execution session is invalid",
            )
        })?;
        let coordinator = self.message_submission_coordinator();
        let _dispatch_guard = match coordinator.as_ref() {
            Some(coordinator) => Some(coordinator.pause_session_dispatch(&session_id).await?),
            None => None,
        };
        self.interrupt_execution_with_dispatch_paused(execution_id, &session_id, &execution)
            .await
    }

    /// Variant of [`Self::interrupt_execution`] for callers that already hold
    /// the per-session dispatch pause guard (such as atomic interrupt-and-send).
    pub async fn interrupt_execution_while_dispatch_paused(
        self: &Arc<Self>,
        execution_id: &VibexExecutionId,
    ) -> VibexResult<()> {
        let execution = VibexUseExecutionRepository::get(&*self.open_migrated()?, execution_id)?
            .ok_or_else(|| {
                VibexError::validation("vibex_use_execution_missing", "execution was not found")
            })?;
        let session_id = execution.session_ref.session_id().ok_or_else(|| {
            VibexError::storage(
                "vibex_use_execution_session_invalid",
                "execution session is invalid",
            )
        })?;
        self.interrupt_execution_with_dispatch_paused(execution_id, &session_id, &execution)
            .await
    }

    async fn interrupt_execution_with_dispatch_paused(
        self: &Arc<Self>,
        execution_id: &VibexExecutionId,
        session_id: &VibexSessionId,
        execution: &DelegationExecution,
    ) -> VibexResult<()> {
        let coordinator = self.message_submission_coordinator();
        let mut conn = self.open_migrated()?;
        if !VibexUseInterruptRepository::request(&conn, execution_id)? {
            // Recover a caller that stopped after the queue status committed
            // but before its execution observer committed the final result.
            if VibexUseInterruptRepository::is_requested(&conn, execution_id)?
                && let Some(submission) =
                    MessageSubmissionRepository::get(&conn, &execution.submission_id)?
                && submission.status.is_terminal()
            {
                self.settle_execution_by_id(
                    execution_id,
                    if submission.status
                        == vibex_core::MessageSubmissionStatus::AmbiguousPromptDispatch
                    {
                        ExecutionOutcome::Ambiguous
                    } else {
                        ExecutionOutcome::Cancelled
                    },
                    Some("interrupted"),
                    None,
                )?;
            }
            return Ok(());
        }
        // The marker is durable before resume/preparation or provider interrupt
        // can yield. The prompt boundary checks it again after preparation.
        let cancelled = MessageSubmissionRepository::cancel_before_dispatch_for_submission(
            &mut conn,
            session_id,
            &execution.submission_id,
        )?;
        let stopped_before_dispatch = !cancelled.is_empty();
        for item in cancelled {
            self.publish_timeline_item(item)?;
        }
        if stopped_before_dispatch {
            self.cancel_orphaned_message_fresh_switches(session_id)
                .await;
            if let Some(coordinator) = coordinator.as_ref() {
                coordinator.notify_progress();
            }
            self.settle_execution_by_id(
                execution_id,
                ExecutionOutcome::Cancelled,
                Some("interrupted"),
                None,
            )?;
            let _ = self.session_interrupts.send(session_id.clone());
            self.execution_progress.notify_waiters();
            return Ok(());
        }
        if coordinator.is_some() {
            self.start_execution_observer(execution_id)?;
        }
        self.interrupt_captured_execution(session_id, execution)
            .await
    }

    /// Interrupts an active provider turn that is not backed by a
    /// `vibex_use_executions` row (for example, a turn started via
    /// `continue_turn` or a direct user send), without cancelling unrelated
    /// queued message submissions.
    pub async fn interrupt_active_session_turn(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<()> {
        let coordinator = self.message_submission_coordinator();
        let _dispatch_guard = match coordinator.as_ref() {
            Some(coordinator) => Some(coordinator.pause_session_dispatch(session_id).await?),
            None => None,
        };
        self.interrupt_active_session_turn_while_dispatch_paused(session_id)
            .await
    }

    /// Variant of [`Self::interrupt_active_session_turn`] for callers that
    /// already hold the per-session dispatch pause guard.
    pub async fn interrupt_active_session_turn_while_dispatch_paused(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<()> {
        let mut conn = self.open_migrated()?;
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        let in_flight = self.session_turn_in_flight(&session.id);
        if !in_flight
            && !matches!(
                session.state,
                AgentSessionState::Running | AgentSessionState::NeedsInput
            )
        {
            return Ok(());
        }
        self.bump_session_interrupt_epoch(&session.id);
        let _ = self.dismiss_waiting_ui_surfaces_for_session(&session.id, "session_interrupted");
        let resolved = match self.resolve_user_input_execution(&conn, &session) {
            Ok(execution) => Some(execution),
            Err(error)
                if !in_flight
                    && matches!(
                        error.code.as_str(),
                        "session_runtime_not_ready" | "session_runtime_selection_missing"
                    ) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        if let Some((selection, binding, _identity, route_key)) = resolved {
            let provider = self.runtime(&route_key)?;
            let capabilities = provider
                .capabilities_for_auth_source(Some(&selection.agent_id), &selection.auth_source);
            if !capabilities.interrupt {
                return Err(VibexError::capability(
                    "acp_interrupt_unsupported",
                    "this provider profile does not support interrupt",
                ));
            }
            provider
                .interrupt(ProviderSessionHandle {
                    binding,
                    capabilities,
                })
                .await?;
        }
        let _ = self.session_interrupts.send(session.id.clone());
        let abandoned =
            self.cancel_pending_user_input_requests(&mut conn, &session.id, "interrupted")?;
        drop(conn);
        for resolution in abandoned {
            self.drain_expired_permission(&session.id, resolution).await;
        }
        agent_initiated_turns::forget_agent_initiated_turn(
            &self.agent_initiated_turns,
            &session.id,
        );
        let conn = self.open_migrated()?;
        SessionRepository::update_state(&conn, &session.id, AgentSessionState::Idle)?;
        if let Some(settled) = self.client_session_snapshot(&conn, &session.id)? {
            self.publish_root_session_update(&conn, settled);
        }
        Ok(())
    }
}
