use super::*;
use vibex_db::VibexUseCancellationRepository;

impl AgentManager {
    pub(super) async fn cancel_agent_delegation_inner(
        self: &Arc<Self>,
        request: CancelAgentDelegationRequest,
    ) -> VibexResult<AgentDelegation> {
        let delegation =
            self.get_agent_delegation(&request.parent_session_id, &request.delegation_id)?;
        // Fence before the lifecycle lock: creation may be awaiting a provider.
        // Any previously captured cascade remains part of this same stop.
        vibex_db::request_delegation_tree_cancellation(
            &mut *self.open_migrated()?,
            &delegation.id,
            false,
        )?;
        let lifecycle_lock = self.delegation_lifecycle_lock(&delegation.id)?;
        let _lifecycle_guard = lifecycle_lock.lock().await;
        let fenced =
            self.get_agent_delegation(&request.parent_session_id, &request.delegation_id)?;
        let executions = VibexUseCancellationRepository::executions_for_task(
            &*self.open_migrated()?,
            &fenced.id,
        )?;
        let mut sessions =
            std::collections::BTreeMap::<VibexSessionId, Vec<VibexExecutionId>>::new();
        for execution in executions {
            if execution.is_settled() {
                continue;
            }
            self.start_execution_observer(&execution.id)?;
            if let Some(session) = execution.session_ref.session_id() {
                sessions.entry(session).or_default().push(execution.id);
            }
        }
        // A card belongs to the child session, not to a round. A task whose
        // round already settled — the child is parked on a card when the stop
        // arrives — contributes no unsettled execution, so the session has to
        // be taken from the task itself or the card outlives the stop.
        if let Some(child) = fenced.child_session_id.clone() {
            sessions.entry(child).or_default();
        }
        let mut interrupted_any = false;
        for (session, ids) in sessions {
            let coordinator = self.message_submission_coordinator();
            let _dispatch_guard = match coordinator {
                Some(coordinator) => Some(coordinator.pause_session_dispatch(&session).await?),
                None => None,
            };
            // Recheck after acquiring the dispatch pause. An earlier round may
            // have ended while waiting; never interrupt its successor.
            let mut admitted = None;
            for id in ids {
                let conn = self.open_migrated()?;
                if let Some(execution) = VibexUseExecutionRepository::get(&conn, &id)?
                    && !execution.is_settled()
                    && let Some(submission) =
                        MessageSubmissionRepository::get(&conn, &execution.submission_id)?
                    && matches!(
                        submission.status,
                        vibex_core::MessageSubmissionStatus::AboutToPrompt
                            | vibex_core::MessageSubmissionStatus::Dispatched
                    )
                {
                    admitted = Some(execution);
                    break;
                }
            }
            // The child's own approval cards die with the task. The provider
            // interrupt below only silences the process: the durable rows stay
            // `Pending`, and an ACP card has no `expires_at_ms` for the expiry
            // sweep to reclaim. Left in place the card stays clickable, the
            // reader's late approval runs the work the stop was meant to
            // prevent, and the parent's wait never sees a terminal task. The
            // rows are cleared before the interrupt so the unwinding turn
            // cannot re-park the session on them.
            let mut abandoned = {
                let mut conn = self.open_migrated()?;
                self.cancel_pending_user_input_requests(&mut conn, &session, "task_cancelled")?
            };
            let had_abandoned = !abandoned.is_empty();
            let mut interrupted_session = false;
            if let Some(execution) = admitted {
                match self
                    .interrupt_captured_execution(&session, &execution)
                    .await
                {
                    Ok(()) => {
                        interrupted_any = true;
                        interrupted_session = true;
                    }
                    Err(error) => {
                        transition_delegation(
                            &*self.open_migrated()?,
                            &fenced.id,
                            DelegationTaskPhase::Cancelling,
                            Some("Waiting for the execution to stop"),
                            Some(&error.code),
                        )?;
                    }
                }
            }
            // Answer the native callback the cleared card was raised from, so
            // the provider stops waiting on a decision that can no longer
            // arrive instead of keeping the attachment parked forever.
            for resolution in abandoned.drain(..) {
                self.drain_expired_permission(&session, resolution).await;
            }
            // Broadcast a fresh session snapshot only when this pass actually
            // cleared pending cards or interrupted a live round; otherwise a
            // maintenance retry on an already-archived child session would
            // spam `SessionUpdated` events on every tick.
            if had_abandoned || interrupted_session {
                let conn = self.open_migrated()?;
                if let Some(settled) = self.client_session_snapshot(&conn, &session)? {
                    self.publish_root_session_update(&conn, settled);
                }
            }
        }
        // Synchronously reconcile any captured execution whose durable
        // `MessageSubmission` has already reached a terminal state (e.g.
        // queued submissions fenced to `cancelled` or a turn that already
        // finished unwinding), instead of leaving the task wedged in
        // `cancelling` waiting on a detached observer.
        let reconcile_once = || -> VibexResult<bool> {
            let executions = VibexUseCancellationRepository::executions_for_task(
                &*self.open_migrated()?,
                &fenced.id,
            )?;
            let mut has_unsettled = false;
            for execution in executions {
                if !execution.is_settled() {
                    let settled_now =
                        self.reconcile_terminal_submission_execution(&execution.id)?;
                    if !settled_now {
                        has_unsettled = true;
                    }
                }
            }
            Ok(has_unsettled)
        };
        if reconcile_once()? && interrupted_any {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
            while tokio::time::Instant::now() < deadline {
                let notified = self.execution_progress.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if !reconcile_once()? {
                    break;
                }
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                let _ =
                    tokio::time::timeout(remaining.min(Duration::from_millis(50)), notified).await;
            }
            let _ = reconcile_once()?;
        }
        // The provider's interrupt acknowledgement is not prompt completion.
        // Only settled, unambiguous execution facts may close the cancellation.
        let mut conn = self.open_migrated()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| {
                VibexError::storage("agent_delegation_cancel_failed", error.to_string())
            })?;
        VibexUseCancellationRepository::settle_task(&tx, &fenced.id)?;
        tx.commit().map_err(|error| {
            VibexError::storage("agent_delegation_cancel_failed", error.to_string())
        })?;
        // The stop is confirmed, so the card has to stop saying the child is
        // still occupied. Without this the reader keeps a spinner for a task
        // the ledger already calls cancelled. The stop itself is already
        // committed, so a card that failed to draw is reported, not raised.
        if let Err(error) = self.sync_agent_delegation_card(&fenced.id) {
            tracing::warn!(
                target: "vibex_agent",
                error_code = %error.code,
                "cancelled task card update failed"
            );
        }
        self.get_agent_delegation(&request.parent_session_id, &fenced.id)
    }

    /// Called while the coordinator dispatch pause is held. Unlike a human
    /// session-wide stop, it does not cancel other inputs queued in this session.
    pub(super) async fn interrupt_captured_execution(
        &self,
        session_id: &VibexSessionId,
        execution: &DelegationExecution,
    ) -> VibexResult<()> {
        let conn = self.open_migrated()?;
        let Some(submission) = MessageSubmissionRepository::get(&conn, &execution.submission_id)?
        else {
            return Ok(());
        };
        if !matches!(
            submission.status,
            vibex_core::MessageSubmissionStatus::AboutToPrompt
                | vibex_core::MessageSubmissionStatus::Dispatched
        ) {
            return Ok(());
        }
        let session = SessionRepository::get(&conn, session_id)?.ok_or_else(|| {
            VibexError::validation("session_not_found", "Agent session was not found")
        })?;
        // Resolve against the committed running binding rather than the
        // prompt-admission gate so an in-flight delegated turn can still be
        // interrupted while a runtime switch (e.g. mode/model change) waits for
        // the session to become idle.
        let (selection, binding, _, route) = self.resolve_user_input_execution(&conn, &session)?;
        drop(conn);
        let provider = self.runtime(&route)?;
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
        let _ = self.session_interrupts.send(session_id.clone());
        Ok(())
    }
}
