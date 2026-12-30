use vibex_core::{
    AgentSessionState, CreateAgentSessionRequest, ErrorCategory, RedactedDiagnostic, ScheduledTask,
    ScheduledTaskDailySchedule, ScheduledTaskId, ScheduledTaskIntervalSchedule, ScheduledTaskRun,
    ScheduledTaskRunId, ScheduledTaskRunStatus, ScheduledTaskRunUpdateRequest,
    ScheduledTaskSchedule, ScheduledTaskStatus, SendAgentMessageRequest, UserMessageDelivery,
    VibexError, VibexResult, VibexSessionId,
};
use vibex_db::ScheduledTaskRepository;

use crate::manager::AgentManager;

pub const DEFAULT_SCHEDULED_TASK_DUE_LIMIT: u32 = 16;
pub const DEFAULT_SCHEDULED_TASK_STALE_AFTER_MS: i64 = 15 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTaskTickResult {
    pub checked: u32,
    pub claimed: u32,
    pub succeeded: u32,
    pub failed: u32,
    pub skipped: u32,
    pub recovered: u32,
    pub outcomes: Vec<ScheduledTaskRunOutcome>,
}

impl ScheduledTaskTickResult {
    fn empty() -> Self {
        Self {
            checked: 0,
            claimed: 0,
            succeeded: 0,
            failed: 0,
            skipped: 0,
            recovered: 0,
            outcomes: Vec::new(),
        }
    }

    fn push_outcome(&mut self, outcome: ScheduledTaskRunOutcome) {
        match outcome.status {
            ScheduledTaskRunStatus::Succeeded => self.succeeded += 1,
            ScheduledTaskRunStatus::Failed => self.failed += 1,
            ScheduledTaskRunStatus::Skipped | ScheduledTaskRunStatus::Canceled => self.skipped += 1,
            ScheduledTaskRunStatus::Queued | ScheduledTaskRunStatus::Running => {}
        }
        self.outcomes.push(outcome);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTaskRunOutcome {
    pub task_id: ScheduledTaskId,
    pub run_id: ScheduledTaskRunId,
    pub session_id: Option<VibexSessionId>,
    pub status: ScheduledTaskRunStatus,
    pub error_code: Option<String>,
}

pub struct ScheduledTaskRunner<'a> {
    manager: &'a AgentManager,
    due_limit: u32,
    stale_after_ms: i64,
}

impl<'a> ScheduledTaskRunner<'a> {
    pub fn new(manager: &'a AgentManager) -> Self {
        Self {
            manager,
            due_limit: DEFAULT_SCHEDULED_TASK_DUE_LIMIT,
            stale_after_ms: DEFAULT_SCHEDULED_TASK_STALE_AFTER_MS,
        }
    }

    pub const fn with_due_limit(mut self, due_limit: u32) -> Self {
        self.due_limit = due_limit;
        self
    }

    pub const fn with_stale_after_ms(mut self, stale_after_ms: i64) -> Self {
        self.stale_after_ms = stale_after_ms;
        self
    }

    pub async fn tick(&self, now_ms: i64) -> VibexResult<ScheduledTaskTickResult> {
        let recovered = self.recover_stale_runs(now_ms)?;
        let mut result = ScheduledTaskTickResult::empty();
        result.recovered = recovered.len() as u32;
        for run in recovered {
            result.push_outcome(ScheduledTaskRunOutcome {
                task_id: run.task_id,
                run_id: run.id,
                session_id: run.session_id,
                status: run.status,
                error_code: run.error_code,
            });
        }

        let conn = self.manager.open_migrated()?;
        let due = ScheduledTaskRepository::list_due(&conn, now_ms, Some(self.due_limit))?;
        result.checked = due.len() as u32;
        drop(conn);

        let mut bot_routine_seen: usize = 0;
        for task in due {
            if matches!(
                task.target,
                vibex_core::ScheduledTaskTarget::BotRoutine { .. }
            ) {
                let due_at_ms = task.next_run_at_ms.unwrap_or(now_ms);
                // 12-hour offline catch-up cutoff: drop ancient missed runs and jump forward.
                if now_ms.saturating_sub(due_at_ms) > vibex_bot::BOT_CATCHUP_WINDOW_MS {
                    let (next_run_at_ms, next_status, _) =
                        next_task_state_after_run(Some(&task), due_at_ms, now_ms);
                    let conn = self.manager.open_migrated()?;
                    ScheduledTaskRepository::mark_task_after_run(
                        &conn,
                        &task.id,
                        next_status,
                        next_run_at_ms,
                        now_ms,
                    )?;
                    result.skipped += 1;
                    continue;
                }
                // 15-second staggering when multiple Bot routines wake simultaneously.
                if bot_routine_seen > 0 {
                    let staggered_at = now_ms.saturating_add(
                        (bot_routine_seen as i64).saturating_mul(vibex_bot::BOT_ROUTINE_STAGGER_MS),
                    );
                    let conn = self.manager.open_migrated()?;
                    ScheduledTaskRepository::mark_task_after_run(
                        &conn,
                        &task.id,
                        ScheduledTaskStatus::Active,
                        Some(staggered_at),
                        now_ms,
                    )?;
                    bot_routine_seen += 1;
                    continue;
                }
                bot_routine_seen += 1;
            }

            let mut conn = self.manager.open_migrated()?;
            let Some((claimed_task, run)) =
                ScheduledTaskRepository::claim_due(&mut conn, &task.id, now_ms)?
            else {
                continue;
            };
            result.claimed += 1;
            drop(conn);

            let outcome = Box::pin(self.execute_claimed_task(claimed_task, run, now_ms)).await?;
            result.push_outcome(outcome);
        }

        Ok(result)
    }

    /// Manually triggers an immediate single run of `task_id` without waiting
    /// for the periodic scheduler tick. Preserves paused tasks' paused status
    /// after completion via [`apply_task_state_after_run`].
    pub async fn run_task_now(
        &self,
        task_id: &ScheduledTaskId,
        now_ms: i64,
    ) -> VibexResult<ScheduledTaskRunOutcome> {
        let conn = self.manager.open_migrated()?;
        let task = ScheduledTaskRepository::get(&conn, task_id)?.ok_or_else(|| {
            VibexError::validation("scheduler/task_not_found", "scheduled task does not exist")
        })?;
        if task.status == ScheduledTaskStatus::Deleted {
            return Err(VibexError::validation(
                "scheduler/task_deleted",
                "deleted scheduled task cannot be run",
            ));
        }
        let active_runs = ScheduledTaskRepository::list_runs(
            &conn,
            vibex_core::ScheduledTaskRunListRequest {
                task_id: Some(task.id.clone()),
                session_id: None,
                status: Some(ScheduledTaskRunStatus::Running),
                limit: Some(1),
            },
        )?;
        if !active_runs.is_empty() {
            return Err(VibexError::validation(
                "scheduler/task_already_running",
                "scheduled task is already running",
            ));
        }
        let run = ScheduledTaskRepository::create_run(
            &conn,
            vibex_core::ScheduledTaskRunCreateRequest {
                task_id: task.id.clone(),
                status: ScheduledTaskRunStatus::Running,
                trigger: vibex_core::ScheduledTaskRunTrigger::Manual,
                session_id: None,
                due_at_ms: now_ms,
                started_at_ms: Some(now_ms),
                ended_at_ms: None,
                attempt: 1,
                error_code: None,
                error_message: None,
                redacted_diagnostics: Vec::new(),
            },
        )?;
        drop(conn);
        Box::pin(self.execute_claimed_task(task, run, now_ms)).await
    }

    pub fn recover_stale_runs(&self, now_ms: i64) -> VibexResult<Vec<ScheduledTaskRun>> {
        let before_ms = now_ms.saturating_sub(self.stale_after_ms);
        let conn = self.manager.open_migrated()?;
        let stale_runs = ScheduledTaskRepository::list_stale_running_runs(
            &conn,
            before_ms,
            Some(self.due_limit),
        )?;
        drop(conn);

        let mut recovered = Vec::with_capacity(stale_runs.len());
        for run in stale_runs {
            let task = self.load_task(&run.task_id)?;
            let (next_run_at_ms, task_status, mut diagnostics) =
                next_task_state_after_run(task.as_ref(), run.due_at_ms, now_ms);
            diagnostics.push(RedactedDiagnostic {
                key: "recoveredBy".to_string(),
                value: "scheduler_tick".to_string(),
            });

            let conn = self.manager.open_migrated()?;
            let updated = ScheduledTaskRepository::update_run(
                &conn,
                ScheduledTaskRunUpdateRequest {
                    id: run.id,
                    status: Some(ScheduledTaskRunStatus::Failed),
                    session_id: None,
                    clear_session_id: false,
                    started_at_ms: None,
                    clear_started_at_ms: false,
                    ended_at_ms: Some(now_ms),
                    clear_ended_at_ms: false,
                    attempt: None,
                    error_code: Some("scheduler/recovered_stale_run".to_string()),
                    clear_error_code: false,
                    error_message: Some(
                        "scheduled task run was recovered after restart".to_string(),
                    ),
                    clear_error_message: false,
                    redacted_diagnostics: Some(diagnostics),
                },
            )?;
            if let Some(task) = task {
                ScheduledTaskRepository::mark_task_after_run(
                    &conn,
                    &task.id,
                    task_status,
                    next_run_at_ms,
                    now_ms,
                )?;
            }
            recovered.push(updated);
        }
        Ok(recovered)
    }

    fn resolve_task_fallback_runtime(
        &self,
        task: &ScheduledTask,
    ) -> VibexResult<vibex_core::SessionRuntimeSelection> {
        self.manager.resolve_initial_runtime_selection(
            task.provider_profile_id.clone(),
            task.provider_kind,
            task.project_id.as_ref(),
            task.workspace_id.as_ref(),
        )
    }

    async fn execute_claimed_task(
        &self,
        task: ScheduledTask,
        run: ScheduledTaskRun,
        now_ms: i64,
    ) -> VibexResult<ScheduledTaskRunOutcome> {
        struct RoutineDeliveryPlan {
            bot_id: vibex_core::BotId,
            task_id: ScheduledTaskId,
            routine_title: String,
            delivery_session_id: VibexSessionId,
        }

        struct PreparedScheduledTurn {
            session: vibex_core::AgentSession,
            runtime: vibex_core::SessionRuntimeSelection,
            prompt: String,
            prompt_context: Option<String>,
            precheck_fingerprint: Option<String>,
            routine_delivery: Option<RoutineDeliveryPlan>,
        }

        let prepared = match &task.target {
            vibex_core::ScheduledTaskTarget::BotRoutine {
                bot_id,
                mode,
                precheck,
                target_session_id,
                delivery_session_id,
            } => {
                let conn = self.manager.open_migrated()?;
                let bot = vibex_db::BotRepository::get(&conn, bot_id)?;
                let Some(bot) = bot else {
                    let err = VibexError::validation(
                        "scheduler/bot_missing",
                        "target bot for scheduled routine no longer exists",
                    );
                    let completed = self.complete_run_with_error(
                        &task,
                        run,
                        ScheduledTaskRunStatus::Skipped,
                        now_ms,
                        &err,
                    )?;
                    // Auto-pause orphaned routines so they stop waking the scheduler forever.
                    let _ = ScheduledTaskRepository::pause(&conn, &task.id);
                    return Ok(outcome_from_run(completed));
                };
                if bot.paused || bot.archived_at_ms.is_some() {
                    let err = VibexError::validation(
                        "scheduler/bot_paused",
                        "target bot is paused or archived; routine run skipped",
                    );
                    let completed = self.complete_run_with_error(
                        &task,
                        run,
                        ScheduledTaskRunStatus::Skipped,
                        now_ms,
                        &err,
                    )?;
                    return Ok(outcome_from_run(completed));
                }

                let open_items = vibex_db::BotItemRepository::list_by_bot(&conn, &bot.id, false)?;
                let mut allowed_project_labels = Vec::new();
                let mut allowed_repo_paths = Vec::new();
                for project_id in &bot.allowed_project_ids {
                    if let Ok(Some(project)) =
                        vibex_db::WorkspaceRepository::get_project(&conn, project_id)
                    {
                        allowed_project_labels.push((project.name, project.root_path.clone()));
                        allowed_repo_paths.push(project.root_path);
                    }
                }

                let previous_fingerprint = ScheduledTaskRepository::list_runs(
                    &conn,
                    vibex_core::ScheduledTaskRunListRequest {
                        task_id: Some(task.id.clone()),
                        session_id: None,
                        status: None,
                        limit: Some(8),
                    },
                )
                .ok()
                .and_then(|runs| {
                    runs.into_iter().filter(|r| r.id != run.id).find_map(|r| {
                        r.redacted_diagnostics
                            .into_iter()
                            .find(|d| d.key == "precheckFingerprint")
                            .map(|d| d.value)
                    })
                });

                let precheck_spec = match precheck {
                    vibex_core::ScheduledTaskPrecheckKind::None => None,
                    vibex_core::ScheduledTaskPrecheckKind::OpenBotItemsStale => {
                        Some(vibex_bot::BotPrecheckSpec::OverdueItemsPresent {
                            overdue_threshold_ms: vibex_bot::BOT_ITEM_STALE_THRESHOLD_MS,
                        })
                    }
                    vibex_core::ScheduledTaskPrecheckKind::GitHeadChanged => {
                        let repo_paths = if allowed_repo_paths.is_empty() {
                            vec![task.workspace_root.clone()]
                        } else {
                            allowed_repo_paths
                        };
                        Some(vibex_bot::BotPrecheckSpec::GitHeadChanged { repo_paths })
                    }
                };

                let mut next_fingerprint: Option<String> = None;
                if let Some(spec) = precheck_spec {
                    match vibex_bot::evaluate_precheck(
                        &spec,
                        previous_fingerprint.as_deref(),
                        &open_items,
                        now_ms,
                    ) {
                        vibex_bot::PrecheckDecision::SkipZeroTokens {
                            fingerprint,
                            reason,
                        } => {
                            let err = VibexError::validation(
                                "scheduler/precheck_noop",
                                format!(
                                    "deterministic precheck skipped without waking model: {reason}"
                                ),
                            )
                            .with_diagnostic("precheckFingerprint", fingerprint);
                            let completed = self.complete_run_with_error(
                                &task,
                                run,
                                ScheduledTaskRunStatus::Skipped,
                                now_ms,
                                &err,
                            )?;
                            return Ok(outcome_from_run(completed));
                        }
                        vibex_bot::PrecheckDecision::RunRequired { fingerprint, .. } => {
                            next_fingerprint = Some(fingerprint);
                        }
                    }
                }

                let bot_workspace_root =
                    vibex_db::WorkspaceRepository::get(&conn, &bot.home_workspace_id)?
                        .map(|(_project, ws)| ws.root_path)
                        .unwrap_or_else(|| task.workspace_root.clone());
                let active_workers = vibex_db::collect_bot_active_workers(&conn, &bot, &open_items)
                    .unwrap_or_default();
                let authorized_forge_repos =
                    vibex_db::list_bot_accessible_forge_repos(&conn, &bot).unwrap_or_default();

                // Pre-validate delivery_session_id before spawning a fresh routine
                // session so archived/deleted delivery targets skip with zero tokens
                // and pause immediately (even if the turn would have been quiet/noop).
                let prevalidated_delivery_sid = if matches!(
                    mode,
                    vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession
                ) {
                    if let Some(explicit_delivery) = delivery_session_id.as_ref() {
                        if !is_active_bot_direct_topic(&conn, &bot, explicit_delivery) {
                            let _ = ScheduledTaskRepository::pause(&conn, &task.id);
                            drop(conn);
                            self.notify_home_session_routine_paused(
                                &bot,
                                explicit_delivery,
                                &task.title,
                                "delivery",
                            );
                            let err = VibexError::validation(
                                "scheduler/routine_delivery_session_unavailable",
                                format!(
                                    "bound delivery session '{}' is archived, deleted, or no longer belongs to this bot; routine paused",
                                    explicit_delivery.as_str()
                                ),
                            );
                            let completed = self.complete_run_with_error(
                                &task,
                                run,
                                ScheduledTaskRunStatus::Skipped,
                                now_ms,
                                &err,
                            )?;
                            return Ok(outcome_from_run(completed));
                        }
                        Some(explicit_delivery.clone())
                    } else {
                        None
                    }
                } else {
                    None
                };

                let resolved_home_target = if matches!(
                    mode,
                    vibex_core::ScheduledTaskBotRoutineMode::HomeSession
                ) {
                    if let Some(explicit_target) = target_session_id.as_ref() {
                        if !is_active_bot_direct_topic(&conn, &bot, explicit_target) {
                            let _ = ScheduledTaskRepository::pause(&conn, &task.id);
                            drop(conn);
                            self.notify_home_session_routine_paused(
                                &bot,
                                explicit_target,
                                &task.title,
                                "target",
                            );
                            let err = VibexError::validation(
                                "scheduler/routine_target_session_unavailable",
                                format!(
                                    "bound target session '{}' is archived, deleted, or no longer belongs to this bot; routine paused",
                                    explicit_target.as_str()
                                ),
                            );
                            let completed = self.complete_run_with_error(
                                &task,
                                run,
                                ScheduledTaskRunStatus::Skipped,
                                now_ms,
                                &err,
                            )?;
                            return Ok(outcome_from_run(completed));
                        }
                        Some((explicit_target.clone(), true))
                    } else {
                        bot.home_session_id
                            .as_ref()
                            .filter(|sid| is_active_bot_direct_topic(&conn, &bot, sid))
                            .map(|sid| (sid.clone(), false))
                    }
                } else {
                    None
                };
                drop(conn);

                if let Some(delivery_sid) = prevalidated_delivery_sid.as_ref() {
                    let active = matches!(
                        self.manager.get_session(delivery_sid).await,
                        Ok(existing)
                            if existing.deleted_at_ms.is_none()
                                && existing.archived_at_ms.is_none()
                    );
                    if !active {
                        if let Ok(conn) = self.manager.open_migrated() {
                            let _ = ScheduledTaskRepository::pause(&conn, &task.id);
                        }
                        self.notify_home_session_routine_paused(
                            &bot,
                            delivery_sid,
                            &task.title,
                            "delivery",
                        );
                        let err = VibexError::validation(
                            "scheduler/routine_delivery_session_unavailable",
                            format!(
                                "bound delivery session '{}' is archived, deleted, or unavailable; routine paused",
                                delivery_sid.as_str()
                            ),
                        );
                        let completed = self.complete_run_with_error(
                            &task,
                            run,
                            ScheduledTaskRunStatus::Skipped,
                            now_ms,
                            &err,
                        )?;
                        return Ok(outcome_from_run(completed));
                    }
                }

                let reused_home = match resolved_home_target {
                    Some((target_sid, true)) => match self.manager.get_session(&target_sid).await {
                        Ok(existing)
                            if existing.deleted_at_ms.is_none()
                                && existing.archived_at_ms.is_none() =>
                        {
                            Some(existing)
                        }
                        _ => {
                            if let Ok(conn) = self.manager.open_migrated() {
                                let _ = ScheduledTaskRepository::pause(&conn, &task.id);
                            }
                            self.notify_home_session_routine_paused(
                                &bot,
                                &target_sid,
                                &task.title,
                                "target",
                            );
                            let err = VibexError::validation(
                                "scheduler/routine_target_session_unavailable",
                                format!(
                                    "bound target session '{}' is archived, deleted, or unavailable; routine paused",
                                    target_sid.as_str()
                                ),
                            );
                            let completed = self.complete_run_with_error(
                                &task,
                                run,
                                ScheduledTaskRunStatus::Skipped,
                                now_ms,
                                &err,
                            )?;
                            return Ok(outcome_from_run(completed));
                        }
                    },
                    Some((home_sid, false)) => self.manager.get_session(&home_sid).await.ok(),
                    None => None,
                };

                let (session, effective_runtime) = match reused_home {
                    Some(existing) => {
                        let effective_runtime =
                            match self.manager.session_desired_runtime_selection(&existing.id) {
                                Some(session_runtime) => session_runtime,
                                None => {
                                    let mut fallback_runtime = match bot.default_runtime.clone() {
                                        Some(default_runtime) => default_runtime,
                                        None => match self.resolve_task_fallback_runtime(&task) {
                                            Ok(runtime) => runtime,
                                            Err(err) => {
                                                let completed = self.complete_run_with_error(
                                                    &task,
                                                    run,
                                                    ScheduledTaskRunStatus::Failed,
                                                    now_ms,
                                                    &err,
                                                )?;
                                                return Ok(outcome_from_run(completed));
                                            }
                                        },
                                    };
                                    vibex_core::clamp_runtime_selection_for_ceiling(
                                        &mut fallback_runtime,
                                        vibex_core::effective_mode_ceiling(
                                            vibex_core::AgentSessionCallerOrigin::Scheduler,
                                        ),
                                    );
                                    fallback_runtime
                                }
                            };
                        (existing, effective_runtime)
                    }
                    None => {
                        let session_kind = match mode {
                            vibex_core::ScheduledTaskBotRoutineMode::LookAround => {
                                vibex_core::BotSessionKind::LookAroundRun
                            }
                            _ => vibex_core::BotSessionKind::RoutineRun,
                        };
                        let session_safety = if matches!(
                            mode,
                            vibex_core::ScheduledTaskBotRoutineMode::LookAround
                        ) {
                            vibex_core::AgentSessionSafety {
                                permission_mode: vibex_core::PermissionMode::AskOnRisk,
                                ask_on_risk: true,
                                bypass_all_permissions: false,
                            }
                        } else {
                            vibex_core::clamp_safety_for_caller(
                                bot.safety.clone(),
                                vibex_core::AgentSessionCallerOrigin::Scheduler,
                            )
                        };
                        let mut routine_runtime = match bot.default_runtime.clone() {
                            Some(default_runtime) => default_runtime,
                            None => match self.resolve_task_fallback_runtime(&task) {
                                Ok(runtime) => runtime,
                                Err(err) => {
                                    let completed = self.complete_run_with_error(
                                        &task,
                                        run,
                                        ScheduledTaskRunStatus::Failed,
                                        now_ms,
                                        &err,
                                    )?;
                                    return Ok(outcome_from_run(completed));
                                }
                            },
                        };
                        vibex_core::clamp_runtime_selection_for_ceiling(
                            &mut routine_runtime,
                            vibex_core::effective_mode_ceiling(
                                vibex_core::AgentSessionCallerOrigin::Scheduler,
                            ),
                        );
                        match self
                            .manager
                            .create_session(CreateAgentSessionRequest {
                                session_id: None,
                                defer_runtime_materialization: false,
                                runtime: routine_runtime.clone(),
                                workspace_root: bot_workspace_root.clone(),
                                workspace_mode: vibex_core::WorkspaceMode::CurrentCheckout,
                                title: Some(format!("Routine: {}", task.title)),
                                safety: Some(session_safety),
                                tools: bot.tools.clone(),
                                side_chat_parent_session_id: None,
                            })
                            .await
                        {
                            Ok(created) => {
                                if let Ok(conn) = self.manager.open_migrated() {
                                    let _ = vibex_db::BotSessionRepository::link(
                                        &conn,
                                        &vibex_core::BotSessionLink {
                                            bot_id: bot.id.clone(),
                                            session_id: created.id.clone(),
                                            kind: session_kind,
                                            external_ref: Some(task.id.as_str().to_string()),
                                            is_home: false,
                                            created_at_ms: now_ms,
                                        },
                                    );
                                }
                                (created, routine_runtime)
                            }
                            Err(err) => {
                                let completed = self.complete_run_with_error(
                                    &task,
                                    run,
                                    ScheduledTaskRunStatus::Failed,
                                    now_ms,
                                    &err,
                                )?;
                                return Ok(outcome_from_run(completed));
                            }
                        }
                    }
                };

                // Assemble full Bot system prompt (SOUL.md, MEMORY.md, open items, host rules)
                // so Routine and LookAround runs never lose Bot identity or durable memory.
                let vibex_home = self
                    .manager
                    .database_path()
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| std::path::PathBuf::from(&bot_workspace_root));
                let paths = vibex_bot::BotHomePaths::for_slug(&vibex_home, &bot.slug);
                let assembled =
                    vibex_bot::BotPromptBuilder::assemble(&vibex_bot::BotPromptContext {
                        bot: &bot,
                        paths: &paths,
                        session_id: &session.id,
                        open_items: &open_items,
                        active_workers: &active_workers,
                        memory_deltas: &[],
                        allowed_project_labels: &allowed_project_labels,
                        authorized_forge_repos: &authorized_forge_repos,
                        today_iso: None,
                    });

                let quiet_hint = match mode {
                    vibex_core::ScheduledTaskBotRoutineMode::LookAround => {
                        "\nHost-enforced read-only mode is active: mutating shell commands and file writes are automatically blocked. To record a genuinely new Up Next follow-up, call `vibex_bot_offer` with `kind: \"up_next_suggestion\"`. If nothing requires owner attention, call `vibex_bot_noop` and keep the reply silent."
                    }
                    vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession
                        if delivery_session_id.is_some() =>
                    {
                        "\nThis routine runs in an isolated inspection session. If nothing requires owner attention, call `vibex_bot_noop` or reply with ONLY `[[QUIET]]` so nothing is posted to the delivery topic. Otherwise, write a concise summary for delivery."
                    }
                    _ => "",
                };
                let safe_title = task.title.replace(['[', ']'], "");
                let wrapped = format!(
                    "[From Routine: {safe_title} · routine · authority=owner_routine]\n{}{quiet_hint}",
                    task.prompt
                );
                let routine_delivery = if matches!(
                    mode,
                    vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession
                ) {
                    delivery_session_id.as_ref().map(|sid| RoutineDeliveryPlan {
                        bot_id: bot.id.clone(),
                        task_id: task.id.clone(),
                        routine_title: task.title.clone(),
                        delivery_session_id: sid.clone(),
                    })
                } else {
                    None
                };
                PreparedScheduledTurn {
                    session,
                    runtime: effective_runtime,
                    prompt: wrapped,
                    prompt_context: Some(assembled.full),
                    precheck_fingerprint: next_fingerprint,
                    routine_delivery,
                }
            }
            vibex_core::ScheduledTaskTarget::FreshWorkspaceSession => {
                // If an active AutomationGraph is bound to this scheduled task,
                // execute the full workflow graph instead of a single prompt.
                let bound_graph = {
                    let conn = self.manager.open_migrated()?;
                    vibex_db::AutomationGraphRepository::find_active_by_scheduled_task_id(
                        &conn, &task.id,
                    )?
                };
                if let Some(graph) = bound_graph {
                    let wf_res = crate::automation::AutomationGraphRunner::new(self.manager)
                        .start_graph(vibex_core::AutomationRunStartRequest {
                            graph_id: graph.id,
                            trigger: vibex_core::AutomationRunTrigger::ScheduledTask,
                            scheduled_task_id: Some(task.id.clone()),
                            input: (!task.prompt.trim().is_empty()).then(|| task.prompt.clone()),
                            retry_from_run_id: None,
                            from_node_id: None,
                            now_ms: Some(now_ms),
                        })
                        .await;
                    let completed = match wf_res {
                        Ok(wf_run) => match wf_run.status {
                            vibex_core::AutomationRunStatus::Succeeded
                            | vibex_core::AutomationRunStatus::Running
                            | vibex_core::AutomationRunStatus::Queued => {
                                let conn = self.manager.open_migrated()?;
                                let updated = ScheduledTaskRepository::update_run(
                                    &conn,
                                    ScheduledTaskRunUpdateRequest {
                                        id: run.id,
                                        status: Some(ScheduledTaskRunStatus::Succeeded),
                                        session_id: wf_run.session_id.clone(),
                                        clear_session_id: false,
                                        started_at_ms: None,
                                        clear_started_at_ms: false,
                                        ended_at_ms: Some(vibex_core::unix_timestamp_ms()),
                                        clear_ended_at_ms: false,
                                        attempt: None,
                                        error_code: None,
                                        clear_error_code: true,
                                        error_message: None,
                                        clear_error_message: true,
                                        redacted_diagnostics: Some(Vec::new()),
                                    },
                                )?;
                                let now = vibex_core::unix_timestamp_ms();
                                let (next_run_at_ms, next_status, _) =
                                    next_task_state_after_run(Some(&task), run.due_at_ms, now);
                                ScheduledTaskRepository::mark_task_after_run(
                                    &conn,
                                    &task.id,
                                    next_status,
                                    next_run_at_ms,
                                    now,
                                )?;
                                updated
                            }
                            vibex_core::AutomationRunStatus::WaitingForApproval => self
                                .complete_run_with_error(
                                    &task,
                                    run,
                                    ScheduledTaskRunStatus::Skipped,
                                    vibex_core::unix_timestamp_ms(),
                                    &VibexError::new(
                                        ErrorCategory::Permission,
                                        "scheduler/permission_required",
                                        "scheduled workflow requires user approval",
                                    ),
                                )?,
                            _ => self.complete_run_with_error(
                                &task,
                                run,
                                ScheduledTaskRunStatus::Failed,
                                vibex_core::unix_timestamp_ms(),
                                &VibexError::new(
                                    ErrorCategory::Provider,
                                    wf_run
                                        .error_code
                                        .as_deref()
                                        .unwrap_or("automation/run_failed"),
                                    wf_run
                                        .error_message
                                        .as_deref()
                                        .unwrap_or("scheduled workflow execution failed"),
                                ),
                            )?,
                        },
                        Err(err) => self.complete_run_with_error(
                            &task,
                            run,
                            ScheduledTaskRunStatus::Failed,
                            vibex_core::unix_timestamp_ms(),
                            &err,
                        )?,
                    };
                    return Ok(outcome_from_run(completed));
                }

                let mut scheduled_runtime = match self.resolve_task_fallback_runtime(&task) {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let completed = self.complete_run_with_error(
                            &task,
                            run,
                            ScheduledTaskRunStatus::Failed,
                            now_ms,
                            &err,
                        )?;
                        return Ok(outcome_from_run(completed));
                    }
                };
                vibex_core::clamp_runtime_selection_for_ceiling(
                    &mut scheduled_runtime,
                    vibex_core::effective_mode_ceiling(
                        vibex_core::AgentSessionCallerOrigin::Scheduler,
                    ),
                );
                let scheduled_safety = vibex_core::clamp_safety_for_caller(
                    task.safety.clone(),
                    vibex_core::AgentSessionCallerOrigin::Scheduler,
                );
                let session = match self
                    .manager
                    .create_session(CreateAgentSessionRequest {
                        session_id: None,
                        defer_runtime_materialization: false,
                        runtime: scheduled_runtime.clone(),
                        workspace_root: task.workspace_root.clone(),
                        workspace_mode: task.workspace_mode,
                        title: Some(format!("Scheduled: {}", task.title)),
                        safety: Some(scheduled_safety),
                        tools: Default::default(),
                        side_chat_parent_session_id: None,
                    })
                    .await
                {
                    Ok(session) => session,
                    Err(err) => {
                        let completed = self.complete_run_with_error(
                            &task,
                            run,
                            ScheduledTaskRunStatus::Failed,
                            now_ms,
                            &err,
                        )?;
                        return Ok(outcome_from_run(completed));
                    }
                };
                PreparedScheduledTurn {
                    session,
                    runtime: scheduled_runtime,
                    prompt: task.prompt.clone(),
                    prompt_context: None,
                    precheck_fingerprint: None,
                    routine_delivery: None,
                }
            }
        };
        let PreparedScheduledTurn {
            session,
            runtime: effective_runtime,
            prompt: effective_prompt,
            prompt_context,
            precheck_fingerprint,
            routine_delivery,
        } = prepared;

        let conn = self.manager.open_migrated()?;
        let mut run = ScheduledTaskRepository::update_run(
            &conn,
            ScheduledTaskRunUpdateRequest {
                id: run.id,
                status: Some(ScheduledTaskRunStatus::Running),
                session_id: Some(session.id.clone()),
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: None,
                clear_ended_at_ms: false,
                attempt: None,
                error_code: None,
                clear_error_code: false,
                error_message: None,
                clear_error_message: false,
                redacted_diagnostics: None,
            },
        )?;
        drop(conn);

        match self
            .manager
            .send_message(SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session.id.clone(),
                message_idempotency_key: format!(
                    "scheduled-task:{}:{}",
                    task.id.as_str(),
                    run.id.as_str()
                ),
                desired_runtime: effective_runtime.clone(),
                text: effective_prompt,
                attachments: Vec::new(),
                reasoning_effort: effective_runtime.reasoning_effort.clone(),
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context,
                provenance: vibex_core::MessageProvenance::SystemContinuation {
                    policy_id: "scheduled_task".to_string(),
                    trigger_event_id: run.id.as_str().to_string(),
                },
            })
            .await
        {
            Ok(_) => {
                let session = self.manager.get_session(&session.id).await?;
                if session.state == AgentSessionState::NeedsInput {
                    let mut err = VibexError::new(
                        ErrorCategory::Permission,
                        "scheduler/permission_required",
                        "scheduled task run requires user input or permission",
                    );
                    if let Some(fp) = precheck_fingerprint {
                        err = err.with_diagnostic("precheckFingerprint", fp);
                    }
                    run = self.complete_run_with_error(
                        &task,
                        run,
                        ScheduledTaskRunStatus::Skipped,
                        now_ms,
                        &err,
                    )?;
                } else {
                    let mut extra_diags = precheck_fingerprint
                        .map(|fp| {
                            vec![RedactedDiagnostic {
                                key: "precheckFingerprint".to_string(),
                                value: fp,
                            }]
                        })
                        .unwrap_or_default();
                    if let Some(plan) = routine_delivery {
                        let delivery_diag = self.maybe_deliver_fresh_routine_output(
                            &session.id,
                            &plan.bot_id,
                            &plan.task_id,
                            &run.id,
                            &plan.routine_title,
                            &plan.delivery_session_id,
                        );
                        if let Some(diag) = delivery_diag {
                            extra_diags.push(diag);
                        }
                    }
                    run = self.complete_run_success(&task, run, now_ms, extra_diags)?;
                }
            }
            Err(err) => {
                run = self.complete_run_with_error(
                    &task,
                    run,
                    ScheduledTaskRunStatus::Failed,
                    now_ms,
                    &err,
                )?;
            }
        }

        Ok(outcome_from_run(run))
    }

    fn complete_run_success(
        &self,
        task: &ScheduledTask,
        run: ScheduledTaskRun,
        now_ms: i64,
        extra_diagnostics: Vec<RedactedDiagnostic>,
    ) -> VibexResult<ScheduledTaskRun> {
        match next_task_state_after_run(Some(task), run.due_at_ms, now_ms) {
            (next_run_at_ms, task_status, diagnostics) if diagnostics.is_empty() => {
                let conn = self.manager.open_migrated()?;
                let run = ScheduledTaskRepository::update_run(
                    &conn,
                    ScheduledTaskRunUpdateRequest {
                        id: run.id,
                        status: Some(ScheduledTaskRunStatus::Succeeded),
                        session_id: run.session_id,
                        clear_session_id: false,
                        started_at_ms: None,
                        clear_started_at_ms: false,
                        ended_at_ms: Some(now_ms),
                        clear_ended_at_ms: false,
                        attempt: None,
                        error_code: None,
                        clear_error_code: true,
                        error_message: None,
                        clear_error_message: true,
                        redacted_diagnostics: Some(extra_diagnostics),
                    },
                )?;
                apply_task_state_after_run(&conn, task, task_status, next_run_at_ms, now_ms)?;
                Ok(run)
            }
            (_, task_status, diagnostics) => {
                let err = VibexError::validation(
                    diagnostics
                        .iter()
                        .find(|entry| entry.key == "scheduleErrorCode")
                        .map(|entry| entry.value.as_str())
                        .unwrap_or("scheduler/schedule_next_run_failed"),
                    "scheduled task next run could not be computed",
                );
                let conn = self.manager.open_migrated()?;
                apply_task_state_after_run(&conn, task, task_status, None, now_ms)?;
                ScheduledTaskRepository::update_run(
                    &conn,
                    ScheduledTaskRunUpdateRequest {
                        id: run.id,
                        status: Some(ScheduledTaskRunStatus::Failed),
                        session_id: run.session_id,
                        clear_session_id: false,
                        started_at_ms: None,
                        clear_started_at_ms: false,
                        ended_at_ms: Some(now_ms),
                        clear_ended_at_ms: false,
                        attempt: None,
                        error_code: Some(err.code),
                        clear_error_code: false,
                        error_message: Some(err.message),
                        clear_error_message: false,
                        redacted_diagnostics: Some(diagnostics),
                    },
                )
            }
        }
    }

    fn complete_run_with_error(
        &self,
        task: &ScheduledTask,
        run: ScheduledTaskRun,
        status: ScheduledTaskRunStatus,
        now_ms: i64,
        err: &VibexError,
    ) -> VibexResult<ScheduledTaskRun> {
        let (mut next_run_at_ms, task_status, mut diagnostics) =
            next_task_state_after_run(Some(task), run.due_at_ms, now_ms);
        diagnostics.push(RedactedDiagnostic {
            key: "errorCategory".to_string(),
            value: format!("{:?}", err.category),
        });
        diagnostics.extend(err.diagnostics.clone());

        let conn = self.manager.open_migrated()?;
        if status == ScheduledTaskRunStatus::Failed
            && matches!(
                task.target,
                vibex_core::ScheduledTaskTarget::BotRoutine { .. }
            )
            && let Some(scheduled_next) = next_run_at_ms
        {
            let recent_runs = ScheduledTaskRepository::list_runs(
                &conn,
                vibex_core::ScheduledTaskRunListRequest {
                    task_id: Some(task.id.clone()),
                    session_id: None,
                    status: None,
                    limit: Some(10),
                },
            )
            .unwrap_or_default();
            let prior_failures = recent_runs
                .iter()
                .filter(|r| r.id != run.id)
                .take_while(|r| r.status == ScheduledTaskRunStatus::Failed)
                .count() as u32;
            let mut backoff = vibex_bot::RoutineBackoffState {
                consecutive_failures: prior_failures,
                backoff_until_ms: None,
                alert_emitted: prior_failures >= vibex_bot::BOT_BACKOFF_ALERT_THRESHOLD,
            };
            let outcome = backoff.record_failure(now_ms);
            next_run_at_ms = Some(scheduled_next.max(outcome.next_allowed_ms));
            diagnostics.push(RedactedDiagnostic {
                key: "backoffConsecutiveFailures".to_string(),
                value: outcome.consecutive_failures.to_string(),
            });
            if outcome.emit_single_alert {
                diagnostics.push(RedactedDiagnostic {
                    key: "backoffAlertOnce".to_string(),
                    value: "true".to_string(),
                });
            }
        }
        let run = ScheduledTaskRepository::update_run(
            &conn,
            ScheduledTaskRunUpdateRequest {
                id: run.id,
                status: Some(status),
                session_id: run.session_id,
                clear_session_id: false,
                started_at_ms: None,
                clear_started_at_ms: false,
                ended_at_ms: Some(now_ms),
                clear_ended_at_ms: false,
                attempt: None,
                error_code: Some(err.code.clone()),
                clear_error_code: false,
                error_message: Some(err.message.clone()),
                clear_error_message: false,
                redacted_diagnostics: Some(diagnostics),
            },
        )?;
        apply_task_state_after_run(&conn, task, task_status, next_run_at_ms, now_ms)?;
        Ok(run)
    }

    fn load_task(&self, task_id: &ScheduledTaskId) -> VibexResult<Option<ScheduledTask>> {
        let conn = self.manager.open_migrated()?;
        ScheduledTaskRepository::get(&conn, task_id)
    }

    fn notify_home_session_routine_paused(
        &self,
        bot: &vibex_core::BotRecord,
        unavailable_session_id: &VibexSessionId,
        routine_title: &str,
        binding_kind: &str,
    ) {
        let Some(home_sid) = bot.home_session_id.as_ref() else {
            return;
        };
        if home_sid == unavailable_session_id {
            return;
        }
        let Ok(mut conn) = self.manager.open_migrated() else {
            return;
        };
        if !is_active_bot_direct_topic(&conn, bot, home_sid) {
            return;
        }
        let message = format!(
            "Paused routine '{}' because its bound {} topic is archived, deleted, or no longer available. Update its target/delivery topic or resume it manually.",
            routine_title, binding_kind
        );
        let correlation = format!(
            "vibex:bot:routine_topic_paused:{}:{}",
            unavailable_session_id.as_str(),
            vibex_core::unix_timestamp_ms()
        );
        if let Ok(item) = vibex_db::TimelineRepository::append(
            &mut conn,
            home_sid,
            vibex_core::TimelineSource::System,
            vibex_core::TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                level: vibex_core::SystemNoticeLevel::Info,
                message,
            }),
            None,
            Some(&correlation),
            vibex_core::TimelineRedactionState::None,
        ) {
            let _ = self.manager.publish_external_timeline_item(item);
        }
    }

    fn maybe_deliver_fresh_routine_output(
        &self,
        routine_session_id: &VibexSessionId,
        bot_id: &vibex_core::BotId,
        task_id: &ScheduledTaskId,
        run_id: &ScheduledTaskRunId,
        routine_title: &str,
        delivery_session_id: &VibexSessionId,
    ) -> Option<RedactedDiagnostic> {
        let Ok(mut conn) = self.manager.open_migrated() else {
            return None;
        };
        let Some(bot) = vibex_db::BotRepository::get(&conn, bot_id).ok().flatten() else {
            return Some(RedactedDiagnostic {
                key: "routineDeliverySkipped".to_string(),
                value: "bot_missing".to_string(),
            });
        };
        // Check delivery topic availability before inspecting quiet/noop so a
        // mid-turn archive or deletion always auto-pauses the routine.
        if !is_active_bot_direct_topic(&conn, &bot, delivery_session_id) {
            let _ = ScheduledTaskRepository::pause(&conn, task_id);
            drop(conn);
            self.notify_home_session_routine_paused(
                &bot,
                delivery_session_id,
                routine_title,
                "delivery",
            );
            return Some(RedactedDiagnostic {
                key: "routineDeliverySkipped".to_string(),
                value: "delivery_session_unavailable".to_string(),
            });
        }

        let has_noop = vibex_db::TimelineRepository::has_provider_correlation_prefix(
            &conn,
            routine_session_id,
            vibex_core::BOT_NOOP_CORRELATION_PREFIX,
        )
        .unwrap_or(false);
        if has_noop {
            return Some(RedactedDiagnostic {
                key: "routineDeliverySkipped".to_string(),
                value: "quiet_or_noop".to_string(),
            });
        }

        let Ok(page) =
            vibex_db::TimelineRepository::fetch_before(&conn, routine_session_id, None, 100)
        else {
            return None;
        };
        let final_reply = page
            .items
            .iter()
            .rev()
            .find_map(|item| match &item.payload {
                vibex_core::TimelinePayload::AgentMessage(msg) if msg.is_final => {
                    Some(msg.text.as_str())
                }
                _ => None,
            })
            .or_else(|| {
                page.items
                    .iter()
                    .rev()
                    .find_map(|item| match &item.payload {
                        vibex_core::TimelinePayload::AgentMessage(msg) => Some(msg.text.as_str()),
                        _ => None,
                    })
            })
            .map(str::trim)
            .unwrap_or("");

        if final_reply.is_empty() || vibex_core::is_bot_quiet_reply(final_reply) {
            return Some(RedactedDiagnostic {
                key: "routineDeliverySkipped".to_string(),
                value: "quiet_or_noop".to_string(),
            });
        }

        let safe_title = routine_title.replace(['[', ']'], "");
        let delivered_text = format!("**Routine: {safe_title}**\n\n{final_reply}");
        let correlation = format!(
            "{}{}:{}",
            vibex_core::BOT_ROUTINE_DELIVERY_CORRELATION_PREFIX,
            task_id.as_str(),
            run_id.as_str()
        );
        match vibex_db::TimelineRepository::append(
            &mut conn,
            delivery_session_id,
            vibex_core::TimelineSource::Agent,
            vibex_core::TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: delivered_text,
                is_final: true,
            }),
            None,
            Some(&correlation),
            vibex_core::TimelineRedactionState::None,
        ) {
            Ok(item) => {
                if let Ok(published) = self.manager.publish_external_timeline_item(item) {
                    self.manager.publish_turn_completed_notification(&published);
                }
                Some(RedactedDiagnostic {
                    key: "routineDeliveredTo".to_string(),
                    value: delivery_session_id.as_str().to_string(),
                })
            }
            Err(_) => Some(RedactedDiagnostic {
                key: "routineDeliverySkipped".to_string(),
                value: "append_failed".to_string(),
            }),
        }
    }
}

fn is_active_bot_direct_topic(
    conn: &vibex_db::DbConnection,
    bot: &vibex_core::BotRecord,
    session_id: &VibexSessionId,
) -> bool {
    let owned_as_direct_topic = bot.home_session_id.as_ref() == Some(session_id)
        || vibex_db::BotSessionRepository::get_by_session(conn, session_id)
            .ok()
            .flatten()
            .is_some_and(|link| {
                link.bot_id == bot.id && link.kind == vibex_core::BotSessionKind::Home
            });
    if !owned_as_direct_topic {
        return false;
    }
    vibex_db::SessionRepository::get(conn, session_id)
        .ok()
        .flatten()
        .is_some_and(|session| session.deleted_at_ms.is_none() && session.archived_at_ms.is_none())
}

fn apply_task_state_after_run(
    conn: &vibex_db::DbConnection,
    snapshot: &ScheduledTask,
    computed_status: ScheduledTaskStatus,
    computed_next_run_at_ms: Option<i64>,
    now_ms: i64,
) -> VibexResult<()> {
    let Some(live) = ScheduledTaskRepository::get(conn, &snapshot.id)? else {
        return Ok(());
    };
    if live.status == ScheduledTaskStatus::Paused {
        ScheduledTaskRepository::mark_task_after_run(
            conn,
            &snapshot.id,
            ScheduledTaskStatus::Paused,
            live.next_run_at_ms,
            now_ms,
        )?;
        return Ok(());
    }
    if live.schedule != snapshot.schedule {
        ScheduledTaskRepository::mark_task_after_run(
            conn,
            &snapshot.id,
            live.status,
            live.next_run_at_ms,
            now_ms,
        )?;
        return Ok(());
    }
    ScheduledTaskRepository::mark_task_after_run(
        conn,
        &snapshot.id,
        computed_status,
        computed_next_run_at_ms,
        now_ms,
    )?;
    Ok(())
}

pub fn next_run_after(
    schedule: &ScheduledTaskSchedule,
    completed_due_at_ms: i64,
    completed_at_ms: i64,
) -> VibexResult<Option<i64>> {
    match schedule {
        ScheduledTaskSchedule::OneShot(_) => Ok(None),
        ScheduledTaskSchedule::Interval(schedule) => {
            next_interval_run_after(schedule, completed_due_at_ms, completed_at_ms)
        }
        ScheduledTaskSchedule::Daily(schedule) => next_daily_run_after(schedule, completed_at_ms),
    }
}

fn next_task_state_after_run(
    task: Option<&ScheduledTask>,
    completed_due_at_ms: i64,
    completed_at_ms: i64,
) -> (Option<i64>, ScheduledTaskStatus, Vec<RedactedDiagnostic>) {
    let Some(task) = task else {
        return (None, ScheduledTaskStatus::Paused, Vec::new());
    };
    match next_run_after(&task.schedule, completed_due_at_ms, completed_at_ms) {
        Ok(next_run_at_ms) => (
            next_run_at_ms,
            if next_run_at_ms.is_some() {
                ScheduledTaskStatus::Active
            } else {
                ScheduledTaskStatus::Paused
            },
            Vec::new(),
        ),
        Err(err) => (
            None,
            ScheduledTaskStatus::Paused,
            vec![
                RedactedDiagnostic {
                    key: "scheduleErrorCode".to_string(),
                    value: err.code,
                },
                RedactedDiagnostic {
                    key: "scheduleErrorMessage".to_string(),
                    value: err.message,
                },
            ],
        ),
    }
}

fn next_interval_run_after(
    schedule: &ScheduledTaskIntervalSchedule,
    completed_due_at_ms: i64,
    completed_at_ms: i64,
) -> VibexResult<Option<i64>> {
    if schedule.every_seconds == 0 {
        return Err(VibexError::validation(
            "scheduler/invalid_interval_schedule",
            "interval schedule everySeconds must be greater than zero",
        ));
    }

    let step_ms = i64::from(schedule.every_seconds) * 1000;
    let mut candidate = completed_due_at_ms.saturating_add(step_ms);
    if candidate < schedule.start_at_ms {
        candidate = schedule.start_at_ms;
    }
    while candidate <= completed_at_ms {
        candidate = candidate.saturating_add(step_ms);
        if schedule
            .end_at_ms
            .is_some_and(|end_at_ms| candidate > end_at_ms)
        {
            return Ok(None);
        }
    }
    if schedule
        .end_at_ms
        .is_some_and(|end_at_ms| candidate > end_at_ms)
    {
        return Ok(None);
    }
    Ok(Some(candidate))
}

fn next_daily_run_after(
    schedule: &ScheduledTaskDailySchedule,
    completed_at_ms: i64,
) -> VibexResult<Option<i64>> {
    if schedule.local_time_minutes >= 24 * 60 {
        return Err(VibexError::validation(
            "scheduler/invalid_daily_schedule",
            "daily schedule localTimeMinutes must be less than 1440",
        ));
    }
    let offset_minutes = timezone_offset_minutes(&schedule.timezone).ok_or_else(|| {
        VibexError::validation(
            "scheduler/unsupported_timezone",
            "daily scheduled task timezone is not supported by the local scheduler",
        )
        .with_diagnostic("timezone", &schedule.timezone)
    })?;

    let candidate = next_daily_candidate(
        completed_at_ms,
        i64::from(schedule.local_time_minutes),
        offset_minutes,
    );
    let candidate = if candidate < schedule.start_at_ms {
        next_daily_candidate(
            schedule.start_at_ms.saturating_sub(1),
            i64::from(schedule.local_time_minutes),
            offset_minutes,
        )
    } else {
        candidate
    };

    if schedule
        .end_at_ms
        .is_some_and(|end_at_ms| candidate > end_at_ms)
    {
        return Ok(None);
    }
    Ok(Some(candidate))
}

fn next_daily_candidate(after_ms: i64, local_time_minutes: i64, offset_minutes: i64) -> i64 {
    const MINUTE_MS: i64 = 60 * 1000;
    const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

    let offset_ms = offset_minutes * MINUTE_MS;
    let local_after_ms = after_ms.saturating_add(offset_ms);
    let local_day_start = local_after_ms.div_euclid(DAY_MS) * DAY_MS;
    let mut local_candidate = local_day_start + local_time_minutes * MINUTE_MS;
    if local_candidate <= local_after_ms {
        local_candidate += DAY_MS;
    }
    local_candidate - offset_ms
}

pub fn is_supported_daily_timezone(timezone: &str) -> bool {
    timezone_offset_minutes(timezone).is_some()
}

fn timezone_offset_minutes(timezone: &str) -> Option<i64> {
    match timezone {
        "UTC" | "Etc/UTC" | "Z" => Some(0),
        "Asia/Shanghai" => Some(8 * 60),
        _ => None,
    }
}

fn outcome_from_run(run: ScheduledTaskRun) -> ScheduledTaskRunOutcome {
    ScheduledTaskRunOutcome {
        task_id: run.task_id,
        run_id: run.id,
        session_id: run.session_id,
        status: run.status,
        error_code: run.error_code,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        AgentProvider, ProviderCreateRequest, ProviderEvent, ProviderSessionHandle,
        ProviderTurnRequest, ProviderTurnResult,
    };
    use vibex_core::{
        FetchTimelineRequest, PermissionRequest, ProviderBinding, ProviderCapabilities,
        ProviderKind, RequestId, ScheduledTaskCreateRequest, ScheduledTaskIntervalSchedule,
        ScheduledTaskOneShotSchedule, TimelinePayload, TimelineRedactionState, TimelineSource,
        VibexResult, WorkspaceMode, unix_timestamp_ms,
    };
    use vibex_db::{apply_migrations, open_database};

    use super::*;

    struct TestAgentProvider;

    fn test_capabilities() -> ProviderCapabilities {
        ProviderCapabilities {
            kind: ProviderKind::Acp,
            version: vibex_core::ProviderVersionInfo {
                provider_version: Some("test".to_string()),
                adapter_version: env!("CARGO_PKG_VERSION").to_string(),
                capability_source: "test_provider".to_string(),
            },
            streaming: true,
            session_persistence: true,
            session_listing: true,
            dynamic_modes: false,
            model_list: false,
            mcp_servers: false,
            slash_commands: false,
            skills: false,
            reasoning_stream: false,
            plan: false,
            tool_invocations: false,
            permission_requests: true,
            elicitation: false,
            image_input: false,
            file_attachments: false,
            fork_rollback: false,
            interrupt: false,
            terminal_tools: false,
            terminal_auth: false,
            terminal_activity_hooks: false,
            goal: vibex_core::GoalCapability::unsupported(),
        }
    }

    #[async_trait::async_trait]
    impl AgentProvider for TestAgentProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            test_capabilities()
        }

        async fn create_session(
            &self,
            request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding: test_binding(request.session_id, request.provider_profile_id),
                capabilities: self.capabilities(),
            })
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
            request: &ProviderTurnRequest,
        ) -> VibexResult<Option<crate::adapter::ProviderTurnExecutionIdentity>> {
            Ok(request.execution_identity.clone())
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            if request.text.to_ascii_lowercase().contains("error") {
                return Err(VibexError::provider(
                    "test_provider_error",
                    "test provider was asked to fail",
                ));
            }

            if request.text.to_ascii_lowercase().contains("permission") {
                return Ok(ProviderTurnResult {
                    stop_reason: None,
                    events: vec![ProviderEvent {
                        source: TimelineSource::Provider,
                        payload: TimelinePayload::PermissionRequest(PermissionRequest {
                            id: RequestId::new(),
                            session_id: request.session_id,
                            project_id: None,
                            workspace_id: None,
                            provider_request_id: Some("test-permission".to_string()),
                            risk_category: vibex_core::PermissionRiskCategory::Command,
                            title: "Run test command".to_string(),
                            details: vec![vibex_core::PermissionActionDetail {
                                label: "command".to_string(),
                                value: "echo test-permission".to_string(),
                            }],
                            allowed_responses: vec![
                                vibex_core::PermissionResponseKind::Approve,
                                vibex_core::PermissionResponseKind::Deny,
                            ],
                            response_options: Vec::new(),
                            status: vibex_core::PermissionRequestStatus::Pending,
                            requested_at_ms: unix_timestamp_ms(),
                            expires_at_ms: None,
                        }),
                        provider_correlation_id: Some("test-permission".to_string()),
                        redaction_state: TimelineRedactionState::None,
                        session_title: None,
                    }],
                    binding_update: None,
                    completed: false,
                });
            }

            Ok(ProviderTurnResult {
                stop_reason: None,
                events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                    vibex_core::AgentMessagePayload {
                        text: format!("Test response to: {}", request.text),
                        is_final: true,
                    },
                ))],
                binding_update: None,
                completed: true,
            })
        }
    }

    fn test_binding(
        session_id: vibex_core::VibexSessionId,
        provider_profile_id: vibex_core::ProviderProfileId,
    ) -> ProviderBinding {
        let now = unix_timestamp_ms();
        ProviderBinding {
            session_id,
            provider_kind: ProviderKind::Acp,
            auth_source: vibex_core::RuntimeAuthSource::provider_profile(provider_profile_id),
            auth_source_revision: 1,
            native: vibex_core::ProviderNativeBinding {
                native_session_id: Some(format!("test-session-{now}")),
                native_thread_id: None,
                native_resume_token: None,
                session_config_state: None,
                redacted_metadata: Vec::new(),
            },
            created_at_ms: now,
            updated_at_ms: now,
        }
    }

    #[test]
    fn next_run_after_handles_interval_and_daily_schedules() {
        let interval = ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
            every_seconds: 60,
            start_at_ms: 1_000,
            end_at_ms: Some(300_000),
        });
        assert_eq!(
            next_run_after(&interval, 1_000, 1_000).unwrap(),
            Some(61_000)
        );
        assert_eq!(
            next_run_after(&interval, 1_000, 130_000).unwrap(),
            Some(181_000)
        );

        let daily = ScheduledTaskSchedule::Daily(ScheduledTaskDailySchedule {
            local_time_minutes: 9 * 60,
            timezone: "UTC".to_string(),
            start_at_ms: 0,
            end_at_ms: None,
        });
        assert_eq!(
            next_run_after(&daily, 0, 8 * 60 * 60 * 1000).unwrap(),
            Some(9 * 60 * 60 * 1000)
        );
        assert_eq!(
            next_run_after(&daily, 0, 10 * 60 * 60 * 1000).unwrap(),
            Some((24 + 9) * 60 * 60 * 1000)
        );
    }

    #[test]
    fn next_run_after_rejects_unsupported_daily_timezone() {
        let daily = ScheduledTaskSchedule::Daily(ScheduledTaskDailySchedule {
            local_time_minutes: 9 * 60,
            timezone: "Mars/Base".to_string(),
            start_at_ms: 0,
            end_at_ms: None,
        });
        let err = next_run_after(&daily, 0, 0).unwrap_err();
        assert_eq!(err.code, "scheduler/unsupported_timezone");
        assert!(!is_supported_daily_timezone("Mars/Base"));
        assert!(is_supported_daily_timezone("UTC"));
        assert!(is_supported_daily_timezone("Asia/Shanghai"));
    }

    #[test]
    fn apply_task_state_after_run_preserves_mid_run_pause_reschedule_and_delete() {
        let db_path = temp_db_path("scheduler-mid-run-mutations");
        let manager = test_manager(&db_path);
        let original_schedule = ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
            every_seconds: 300,
            start_at_ms: 1_000,
            end_at_ms: None,
        });
        let task_paused = insert_task(
            &db_path,
            "Mid-run pause",
            "prompt",
            original_schedule.clone(),
            Some(1_000),
        );
        let task_rescheduled = insert_task(
            &db_path,
            "Mid-run reschedule",
            "prompt",
            original_schedule.clone(),
            Some(1_000),
        );
        let task_deleted = insert_task(
            &db_path,
            "Mid-run delete",
            "prompt",
            original_schedule,
            Some(1_000),
        );

        let conn = manager.open_migrated().unwrap();
        ScheduledTaskRepository::pause(&conn, &task_paused.id).unwrap();
        apply_task_state_after_run(
            &conn,
            &task_paused,
            ScheduledTaskStatus::Active,
            Some(301_000),
            2_000,
        )
        .unwrap();
        let after_pause = ScheduledTaskRepository::get(&conn, &task_paused.id)
            .unwrap()
            .unwrap();
        assert_eq!(after_pause.status, ScheduledTaskStatus::Paused);
        assert_eq!(after_pause.next_run_at_ms, Some(1_000));

        let new_schedule = ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
            every_seconds: 1_800,
            start_at_ms: 2_000,
            end_at_ms: None,
        });
        ScheduledTaskRepository::update(
            &conn,
            vibex_core::ScheduledTaskUpdateRequest {
                id: task_rescheduled.id.clone(),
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
                schedule: Some(new_schedule.clone()),
                safety: None,
                next_run_at_ms: Some(1_802_000),
                clear_next_run_at_ms: false,
            },
        )
        .unwrap();
        apply_task_state_after_run(
            &conn,
            &task_rescheduled,
            ScheduledTaskStatus::Active,
            Some(301_000),
            2_000,
        )
        .unwrap();
        let after_reschedule = ScheduledTaskRepository::get(&conn, &task_rescheduled.id)
            .unwrap()
            .unwrap();
        assert_eq!(after_reschedule.schedule, new_schedule);
        assert_eq!(after_reschedule.next_run_at_ms, Some(1_802_000));

        ScheduledTaskRepository::soft_delete(&conn, &task_deleted.id).unwrap();
        apply_task_state_after_run(
            &conn,
            &task_deleted,
            ScheduledTaskStatus::Active,
            Some(301_000),
            2_000,
        )
        .unwrap();
        assert!(
            ScheduledTaskRepository::get(&conn, &task_deleted.id)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn scheduled_one_shot_runs_once_through_test_provider() {
        let db_path = temp_db_path("scheduler-one-shot");
        let manager = test_manager(&db_path);
        let task = insert_task(
            &db_path,
            "One shot",
            "scheduled hello",
            ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule { run_at_ms: 1_000 }),
            Some(1_000),
        );

        let runner = ScheduledTaskRunner::new(&manager).with_stale_after_ms(10_000);
        let first_result = runner.tick(1_000).await.unwrap();
        assert_eq!(first_result.checked, 1);
        assert_eq!(first_result.claimed, 1);
        assert_eq!(first_result.succeeded, 1);
        assert_eq!(first_result.outcomes[0].task_id, task.id);
        assert!(first_result.outcomes[0].session_id.is_some());

        let result = runner.tick(1_000).await.unwrap();
        assert_eq!(result.checked, 0);
        assert_eq!(result.claimed, 0);

        let conn = open_database(&db_path).unwrap();
        let stored = ScheduledTaskRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, ScheduledTaskStatus::Paused);
        assert_eq!(stored.next_run_at_ms, None);
        let runs = ScheduledTaskRepository::list_runs(
            &conn,
            vibex_core::ScheduledTaskRunListRequest {
                task_id: Some(task.id.clone()),
                session_id: None,
                status: Some(ScheduledTaskRunStatus::Succeeded),
                limit: Some(10),
            },
        )
        .unwrap();
        assert_eq!(runs.len(), 1);

        let page = manager
            .fetch_timeline(FetchTimelineRequest {
                session_id: result
                    .outcomes
                    .first()
                    .and_then(|outcome| outcome.session_id.clone())
                    .or_else(|| first_result.outcomes[0].session_id.clone())
                    .unwrap_or_else(|| runs[0].session_id.clone().unwrap()),
                after_sequence: Some(0),
                before_sequence: None,
                limit: 100,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        assert!(page.items.iter().any(|item| {
            matches!(
                &item.payload,
                TimelinePayload::UserMessage(payload) if payload.text == "scheduled hello"
            )
        }));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn scheduled_interval_advances_next_run_after_success() {
        let db_path = temp_db_path("scheduler-interval");
        let manager = test_manager(&db_path);
        let task = insert_task(
            &db_path,
            "Interval",
            "interval hello",
            ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                every_seconds: 60,
                start_at_ms: 1_000,
                end_at_ms: None,
            }),
            Some(1_000),
        );

        let result = ScheduledTaskRunner::new(&manager)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(result.succeeded, 1);

        let conn = open_database(&db_path).unwrap();
        let stored = ScheduledTaskRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, ScheduledTaskStatus::Active);
        assert_eq!(stored.next_run_at_ms, Some(61_000));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn scheduled_prompt_failure_records_terminal_failed_run() {
        let db_path = temp_db_path("scheduler-failure");
        let manager = test_manager(&db_path);
        let task = insert_task(
            &db_path,
            "Fail once",
            "please error",
            ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule { run_at_ms: 1_000 }),
            Some(1_000),
        );

        let result = ScheduledTaskRunner::new(&manager)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(result.failed, 1);
        assert_eq!(
            result.outcomes[0].error_code.as_deref(),
            Some("test_provider_error")
        );

        let conn = open_database(&db_path).unwrap();
        let runs = ScheduledTaskRepository::list_runs(
            &conn,
            vibex_core::ScheduledTaskRunListRequest {
                task_id: Some(task.id.clone()),
                session_id: None,
                status: Some(ScheduledTaskRunStatus::Failed),
                limit: Some(10),
            },
        )
        .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].error_code.as_deref(), Some("test_provider_error"));
        assert_eq!(
            ScheduledTaskRepository::get(&conn, &task.id)
                .unwrap()
                .unwrap()
                .status,
            ScheduledTaskStatus::Paused
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn scheduled_permission_request_records_skipped_run() {
        let db_path = temp_db_path("scheduler-permission");
        let manager = test_manager(&db_path);
        let task = insert_task(
            &db_path,
            "Needs permission",
            "please request permission",
            ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule { run_at_ms: 1_000 }),
            Some(1_000),
        );

        let result = ScheduledTaskRunner::new(&manager)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(result.skipped, 1);
        assert_eq!(
            result.outcomes[0].error_code.as_deref(),
            Some("scheduler/permission_required")
        );

        let conn = open_database(&db_path).unwrap();
        let runs = ScheduledTaskRepository::list_runs(
            &conn,
            vibex_core::ScheduledTaskRunListRequest {
                task_id: Some(task.id.clone()),
                session_id: None,
                status: Some(ScheduledTaskRunStatus::Skipped),
                limit: Some(10),
            },
        )
        .unwrap();
        assert_eq!(runs.len(), 1);
        assert!(runs[0].session_id.is_some());
        let session = manager
            .get_session(runs[0].session_id.as_ref().unwrap())
            .await
            .unwrap();
        assert_eq!(session.state, AgentSessionState::NeedsInput);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn stale_running_run_recovers_and_reschedules_interval() {
        let db_path = temp_db_path("scheduler-recovery");
        let manager = test_manager(&db_path);
        let task = insert_task(
            &db_path,
            "Recover interval",
            "recover",
            ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
                every_seconds: 60,
                start_at_ms: 1_000,
                end_at_ms: None,
            }),
            Some(1_000),
        );

        let mut conn = open_database(&db_path).unwrap();
        let (_task, run) = ScheduledTaskRepository::claim_due(&mut conn, &task.id, 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(run.status, ScheduledTaskRunStatus::Running);
        drop(conn);

        let result = ScheduledTaskRunner::new(&manager)
            .with_stale_after_ms(1)
            .tick(2_000)
            .await
            .unwrap();
        assert_eq!(result.recovered, 1);
        assert_eq!(result.failed, 1);
        assert_eq!(
            result.outcomes[0].error_code.as_deref(),
            Some("scheduler/recovered_stale_run")
        );

        let conn = open_database(&db_path).unwrap();
        let stored = ScheduledTaskRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, ScheduledTaskStatus::Active);
        assert_eq!(stored.next_run_at_ms, Some(61_000));

        cleanup_db(db_path);
    }

    type RecordedTurn = (VibexSessionId, Option<vibex_core::SessionRuntimeSelection>);

    #[derive(Clone, Default)]
    struct RecordingAgentProvider {
        turns: Arc<std::sync::Mutex<Vec<RecordedTurn>>>,
    }

    impl RecordingAgentProvider {
        fn recorded_turns(&self) -> Vec<RecordedTurn> {
            self.turns.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl AgentProvider for RecordingAgentProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            test_capabilities()
        }

        async fn create_session(
            &self,
            request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding: test_binding(request.session_id, request.provider_profile_id),
                capabilities: self.capabilities(),
            })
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
            request: &ProviderTurnRequest,
        ) -> VibexResult<Option<crate::adapter::ProviderTurnExecutionIdentity>> {
            Ok(request.execution_identity.clone())
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            self.turns
                .lock()
                .unwrap()
                .push((request.session_id, request.required_runtime));
            Ok(ProviderTurnResult {
                stop_reason: None,
                events: vec![ProviderEvent::agent(TimelinePayload::AgentMessage(
                    vibex_core::AgentMessagePayload {
                        text: format!("Recorded response to: {}", request.text),
                        is_final: true,
                    },
                ))],
                binding_update: None,
                completed: true,
            })
        }
    }

    fn antigravity_selection(
        conn: &rusqlite::Connection,
        model_id: &str,
        reasoning_effort: Option<&str>,
        mode_id: Option<&str>,
    ) -> vibex_core::SessionRuntimeSelection {
        let agent_id = vibex_core::AgentId::parse("antigravity").unwrap();
        let definition = vibex_core::builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.id == agent_id)
            .expect("antigravity is a builtin agent");
        let now = unix_timestamp_ms();
        vibex_db::AgentConfigRepository::upsert(
            conn,
            &vibex_core::AgentConfig {
                agent_id: agent_id.clone(),
                runtime_kind: definition.runtime_kind,
                source_kind: definition.source_kind,
                label_override: None,
                description_override: None,
                enabled: true,
                order_index: definition.order_index,
                command: definition.command,
                env: Default::default(),
                params: definition.params,
                program_preference: vibex_core::AgentProgramPreference::PreferUser,
                created_at_ms: now,
                updated_at_ms: now,
                deleted_at_ms: None,
            },
        )
        .unwrap();
        let auth_context =
            vibex_db::AgentAuthContextRepository::ensure_default(conn, &agent_id).unwrap();
        let mut selection = vibex_core::SessionRuntimeSelection {
            agent_id,
            auth_source: vibex_core::RuntimeAuthSource::agent_account(auth_context.id),
            model: vibex_core::RuntimeModelSelection::explicit(model_id),
            reasoning_effort: reasoning_effort.map(str::to_string),
            mode_id: mode_id.map(str::to_string),
            config_values: std::collections::BTreeMap::new(),
        };
        selection
            .config_values
            .insert("thinking".to_string(), "on".to_string());
        selection
    }

    fn insert_bot_with_home(
        conn: &rusqlite::Connection,
        slug: &str,
        default_runtime: Option<vibex_core::SessionRuntimeSelection>,
        home_session_id: Option<VibexSessionId>,
    ) -> vibex_core::BotRecord {
        let now = unix_timestamp_ms();
        let bot = vibex_core::BotRecord {
            id: vibex_core::BotId::new(),
            slug: slug.to_string(),
            name: "Routine Bot".to_string(),
            description: "Routine test bot".to_string(),
            backing_kind: Default::default(),
            cloud_assistant_account_id: None,
            template_id: None,
            avatar: vibex_core::BotAvatar {
                kind: vibex_core::BotAvatarKind::default(),
                tile_color: vibex_core::BotAvatarColor::Indigo,
                outfit: None,
                revision: 1,
            },
            reply_style: vibex_core::BotReplyStyle::Concise,
            soul: "# Soul\nStay focused.".to_string(),
            soul_sha256: "test-soul".to_string(),
            paused: false,
            first_look_completed: false,
            default_runtime,
            autonomy_preset: vibex_core::BotAutonomyPreset::Cautious,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: vibex_core::SessionToolSettings::default(),
            execution_policy: vibex_core::BotExecutionPolicy::DelegateCodeWork,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            home_workspace_id: vibex_core::WorkspaceId::new(),
            home_session_id,
            accepted_offers: Vec::new(),
            memory_config: vibex_core::BotMemoryConfig::default(),
            look_around: vibex_core::BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: now,
            updated_at_ms: now,
            archived_at_ms: None,
        };
        vibex_db::BotRepository::insert(conn, &bot).unwrap();
        bot
    }

    fn insert_bot_routine_task(
        conn: &rusqlite::Connection,
        bot_id: &vibex_core::BotId,
        title: &str,
        prompt: &str,
        mode: vibex_core::ScheduledTaskBotRoutineMode,
        due_at_ms: i64,
    ) -> ScheduledTask {
        let mut task = ScheduledTaskRepository::create(
            conn,
            ScheduledTaskCreateRequest {
                title: title.to_string(),
                prompt: prompt.to_string(),
                project_id: None,
                workspace_id: None,
                workspace_root: format!("/tmp/vibex-bot-routine-{title}"),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                provider_kind: ProviderKind::Acp,
                provider_profile_id: None,
                schedule: ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule {
                    run_at_ms: due_at_ms,
                }),
                safety: None,
                next_run_at_ms: Some(due_at_ms),
            },
        )
        .unwrap();
        let target = vibex_core::ScheduledTaskTarget::BotRoutine {
            bot_id: bot_id.clone(),
            mode,
            precheck: vibex_core::ScheduledTaskPrecheckKind::None,
            target_session_id: None,
            delivery_session_id: None,
        };
        vibex_db::set_scheduled_task_target(conn, &task.id, &target).unwrap();
        task.target = target;
        task
    }

    #[tokio::test]
    async fn bot_routine_home_session_preserves_manually_switched_runtime() {
        let db_path = temp_db_path("bot-routine-home-runtime");
        let antigravity_provider = Arc::new(RecordingAgentProvider::default());
        let fallback_provider = Arc::new(RecordingAgentProvider::default());
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            Some(vibex_core::AgentId::parse("opencode").unwrap()),
            vec![
                (
                    vibex_core::AgentId::parse("opencode").unwrap(),
                    fallback_provider.clone(),
                ),
                (
                    vibex_core::AgentId::parse("antigravity").unwrap(),
                    antigravity_provider.clone(),
                ),
            ],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default = antigravity_selection(&conn, "gemini-3-pro", Some("low"), Some("code"));
        let manually_switched =
            antigravity_selection(&conn, "gemini-4-neon", Some("high"), Some("code"));
        drop(conn);

        let home_session = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "/tmp/vibex-bot-home".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Bot Home".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let before_switch = harness
            .runtime_selection()
            .get_selection_state(&home_session.id)
            .unwrap();
        let mut switched_state = harness
            .runtime_selection()
            .set_desired_runtime(vibex_core::SetDesiredAgentSessionRuntimeRequest {
                session_id: home_session.id.clone(),
                idempotency_key: "manual-switch-home".to_string(),
                expected_revision: before_switch.session_revision,
                expected_selection_revision: before_switch.selection_revision,
                desired: manually_switched.clone(),
                interaction: vibex_core::RuntimeSelectionInteraction::Seamless,
            })
            .await
            .unwrap();
        for _ in 0..200 {
            if switched_state.status == vibex_core::SessionRuntimeSelectionStatus::Ready
                && switched_state.effective == manually_switched
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            switched_state = harness
                .runtime_selection()
                .get_selection_state(&home_session.id)
                .unwrap();
        }
        assert_eq!(
            switched_state.status,
            vibex_core::SessionRuntimeSelectionStatus::Ready
        );
        assert_eq!(switched_state.desired, manually_switched);
        assert_eq!(switched_state.effective, manually_switched);

        let conn = harness.open_migrated().unwrap();
        let bot = insert_bot_with_home(
            &conn,
            "home-runtime-bot",
            Some(bot_default),
            Some(home_session.id.clone()),
        );
        let task = insert_bot_routine_task(
            &conn,
            &bot.id,
            "Daily digest",
            "Check progress",
            vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
            1_000,
        );
        drop(conn);

        let result = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(result.succeeded, 1);
        assert_eq!(result.outcomes[0].task_id, task.id);
        assert_eq!(result.outcomes[0].session_id, Some(home_session.id.clone()));

        // Fallback opencode provider must never be invoked.
        assert!(fallback_provider.recorded_turns().is_empty());
        let recorded = antigravity_provider.recorded_turns();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, home_session.id);
        assert_eq!(recorded[0].1.as_ref(), Some(&manually_switched));

        // HomeSession runtime must stay untouched without any extra runtime switch.
        let after_run = harness
            .runtime_selection()
            .get_selection_state(&home_session.id)
            .unwrap();
        assert_eq!(after_run.desired, manually_switched);
        assert_eq!(after_run.effective, manually_switched);
        assert_eq!(
            after_run.selection_revision,
            switched_state.selection_revision
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn bot_routine_new_sessions_use_bot_default_runtime_without_fallback_override() {
        let db_path = temp_db_path("bot-routine-new-sessions");
        let antigravity_provider = Arc::new(RecordingAgentProvider::default());
        let fallback_provider = Arc::new(RecordingAgentProvider::default());
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            Some(vibex_core::AgentId::parse("opencode").unwrap()),
            vec![
                (
                    vibex_core::AgentId::parse("opencode").unwrap(),
                    fallback_provider.clone(),
                ),
                (
                    vibex_core::AgentId::parse("antigravity").unwrap(),
                    antigravity_provider.clone(),
                ),
            ],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default =
            antigravity_selection(&conn, "gemini-4-neon", Some("medium"), Some("code"));
        let bot = insert_bot_with_home(&conn, "new-session-bot", Some(bot_default.clone()), None);
        let routine_task = insert_bot_routine_task(
            &conn,
            &bot.id,
            "Isolated routine",
            "Run isolated check",
            vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            1_000,
        );
        drop(conn);

        let first = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(first.succeeded, 1);
        assert_eq!(first.outcomes[0].task_id, routine_task.id);
        let routine_sid = first.outcomes[0].session_id.clone().unwrap();

        let conn = harness.open_migrated().unwrap();
        let look_around_task = insert_bot_routine_task(
            &conn,
            &bot.id,
            "Look around",
            "Inspect workspace",
            vibex_core::ScheduledTaskBotRoutineMode::LookAround,
            2_000,
        );
        drop(conn);

        let second = ScheduledTaskRunner::new(&harness)
            .tick(2_000)
            .await
            .unwrap();
        assert_eq!(second.succeeded, 1);
        assert_eq!(second.outcomes[0].task_id, look_around_task.id);
        let look_around_sid = second.outcomes[0].session_id.clone().unwrap();
        assert_ne!(routine_sid, look_around_sid);

        // Generic ProviderKind::Acp fallback (opencode) must never be invoked.
        assert!(fallback_provider.recorded_turns().is_empty());
        let recorded = antigravity_provider.recorded_turns();
        assert_eq!(recorded.len(), 2);
        assert_eq!(
            recorded[0],
            (routine_sid.clone(), Some(bot_default.clone()))
        );
        assert_eq!(
            recorded[1],
            (look_around_sid.clone(), Some(bot_default.clone()))
        );

        // Both created sessions must stay at selection_revision 1 with bot.default_runtime
        // (no fallback-triggered switch during send_message).
        for sid in [&routine_sid, &look_around_sid] {
            let state = harness
                .runtime_selection()
                .get_selection_state(sid)
                .unwrap();
            assert_eq!(state.desired, bot_default);
            assert_eq!(state.effective, bot_default);
            assert_eq!(state.selection_revision, 1);
        }

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn bot_routine_skips_eager_fallback_resolution_when_runtime_is_known() {
        let db_path = temp_db_path("bot-routine-no-fallback-profile");
        let antigravity_provider = Arc::new(RecordingAgentProvider::default());
        // Intentionally install NO default provider profile for `opencode` / ProviderKind::Acp
        // so calling `resolve_initial_runtime_selection(None, ProviderKind::Acp, ..)` fails.
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            None,
            vec![(
                vibex_core::AgentId::parse("antigravity").unwrap(),
                antigravity_provider.clone(),
            )],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default = antigravity_selection(&conn, "gemini-4-neon", Some("high"), Some("code"));
        drop(conn);

        let home_session = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "/tmp/vibex-bot-no-fallback".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Bot Home".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let conn = harness.open_migrated().unwrap();
        let bot = insert_bot_with_home(
            &conn,
            "no-fallback-bot",
            Some(bot_default.clone()),
            Some(home_session.id.clone()),
        );
        insert_bot_routine_task(
            &conn,
            &bot.id,
            "Home ping",
            "Check home",
            vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
            1_000,
        );
        drop(conn);

        let home_tick = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(home_tick.succeeded, 1);
        assert_eq!(
            home_tick.outcomes[0].session_id,
            Some(home_session.id.clone())
        );

        let conn = harness.open_migrated().unwrap();
        insert_bot_routine_task(
            &conn,
            &bot.id,
            "Look around no fallback",
            "Check read-only",
            vibex_core::ScheduledTaskBotRoutineMode::LookAround,
            2_000,
        );
        drop(conn);

        let look_tick = ScheduledTaskRunner::new(&harness)
            .tick(2_000)
            .await
            .unwrap();
        assert_eq!(look_tick.succeeded, 1);
        let look_sid = look_tick.outcomes[0].session_id.clone().unwrap();

        let recorded = antigravity_provider.recorded_turns();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0], (home_session.id, Some(bot_default.clone())));
        assert_eq!(recorded[1], (look_sid, Some(bot_default)));

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn fresh_workspace_session_resolves_runtime_from_task_provider_kind() {
        let db_path = temp_db_path("fresh-workspace-runtime");
        let codex_provider = Arc::new(RecordingAgentProvider::default());
        let harness = crate::test_support::TestRuntimeHarness::new(
            &db_path,
            vibex_core::AgentId::parse("codex").unwrap(),
            codex_provider.clone(),
        );
        let task = insert_task(
            &db_path,
            "Fresh workspace",
            "run scheduled check",
            ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule { run_at_ms: 1_000 }),
            Some(1_000),
        );

        let result = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(result.succeeded, 1);
        assert_eq!(result.outcomes[0].task_id, task.id);
        let session_id = result.outcomes[0].session_id.clone().unwrap();

        let recorded = codex_provider.recorded_turns();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, session_id);
        let resolved = recorded[0].1.as_ref().unwrap();
        assert_eq!(resolved.agent_id.as_str(), "codex");
        assert_eq!(resolved.model_id(), Some("test-model"));

        let state = harness
            .runtime_selection()
            .get_selection_state(&session_id)
            .unwrap();
        assert_eq!(state.desired, *resolved);
        assert_eq!(state.effective, *resolved);
        assert_eq!(state.selection_revision, 1);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn fresh_workspace_session_records_failed_run_when_fallback_runtime_resolution_fails() {
        let db_path = temp_db_path("fresh-workspace-fallback-failure");
        let codex_provider = Arc::new(RecordingAgentProvider::default());
        // Install no default provider profile for `codex` so fallback resolution fails.
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            None,
            vec![(
                vibex_core::AgentId::parse("codex").unwrap(),
                codex_provider.clone(),
            )],
        );
        let task = insert_task(
            &db_path,
            "Fresh workspace missing profile",
            "run scheduled check",
            ScheduledTaskSchedule::OneShot(ScheduledTaskOneShotSchedule { run_at_ms: 1_000 }),
            Some(1_000),
        );

        let result = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(result.checked, 1);
        assert_eq!(result.claimed, 1);
        assert_eq!(result.succeeded, 0);
        assert_eq!(result.failed, 1);
        assert_eq!(result.outcomes.len(), 1);
        assert_eq!(result.outcomes[0].task_id, task.id);
        assert_eq!(result.outcomes[0].status, ScheduledTaskRunStatus::Failed);
        assert!(result.outcomes[0].session_id.is_none());
        let outcome_error_code = result.outcomes[0]
            .error_code
            .as_deref()
            .expect("failed run outcome must carry an error code");
        assert!(!outcome_error_code.is_empty());
        assert!(codex_provider.recorded_turns().is_empty());

        let conn = open_database(&db_path).unwrap();
        let runs = ScheduledTaskRepository::list_runs(
            &conn,
            vibex_core::ScheduledTaskRunListRequest {
                task_id: Some(task.id.clone()),
                session_id: None,
                status: None,
                limit: Some(10),
            },
        )
        .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, ScheduledTaskRunStatus::Failed);
        assert_eq!(runs[0].ended_at_ms, Some(1_000));
        assert_eq!(runs[0].error_code.as_deref(), Some(outcome_error_code));
        assert!(
            runs[0]
                .error_message
                .as_deref()
                .is_some_and(|message| !message.is_empty())
        );
        assert!(
            ScheduledTaskRepository::list_stale_running_runs(&conn, i64::MAX, Some(10))
                .unwrap()
                .is_empty()
        );
        let stored = ScheduledTaskRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, ScheduledTaskStatus::Paused);
        assert_eq!(stored.next_run_at_ms, None);

        cleanup_db(db_path);
    }

    type CapturedRoutinePrompt = (VibexSessionId, Option<String>);

    #[derive(Clone, Default)]
    struct ScriptedRoutineProvider {
        captured_prompts: Arc<std::sync::Mutex<Vec<CapturedRoutinePrompt>>>,
        reply_text: Arc<std::sync::Mutex<String>>,
        emit_noop_notice: Arc<std::sync::atomic::AtomicBool>,
    }

    impl ScriptedRoutineProvider {
        fn with_reply(reply: &str) -> Self {
            Self {
                captured_prompts: Arc::new(std::sync::Mutex::new(Vec::new())),
                reply_text: Arc::new(std::sync::Mutex::new(reply.to_string())),
                emit_noop_notice: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            }
        }

        fn set_reply(&self, reply: &str) {
            *self.reply_text.lock().unwrap() = reply.to_string();
        }

        fn set_emit_noop(&self, enabled: bool) {
            self.emit_noop_notice
                .store(enabled, std::sync::atomic::Ordering::SeqCst);
        }

        fn captured(&self) -> Vec<(VibexSessionId, Option<String>)> {
            self.captured_prompts.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl AgentProvider for ScriptedRoutineProvider {
        fn kind(&self) -> ProviderKind {
            ProviderKind::Acp
        }

        fn capabilities(&self) -> ProviderCapabilities {
            test_capabilities()
        }

        async fn create_session(
            &self,
            request: ProviderCreateRequest,
        ) -> VibexResult<ProviderSessionHandle> {
            Ok(ProviderSessionHandle {
                binding: test_binding(request.session_id, request.provider_profile_id),
                capabilities: self.capabilities(),
            })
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
            request: &ProviderTurnRequest,
        ) -> VibexResult<Option<crate::adapter::ProviderTurnExecutionIdentity>> {
            Ok(request.execution_identity.clone())
        }

        async fn send_turn(
            &self,
            _handle: ProviderSessionHandle,
            request: ProviderTurnRequest,
        ) -> VibexResult<ProviderTurnResult> {
            self.captured_prompts
                .lock()
                .unwrap()
                .push((request.session_id, Some(request.text.clone())));
            let mut events = Vec::new();
            if self
                .emit_noop_notice
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                events.push(ProviderEvent {
                    source: TimelineSource::System,
                    payload: TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
                        level: vibex_core::SystemNoticeLevel::Info,
                        message: "Bot noop (silent): nothing actionable".to_string(),
                    }),
                    provider_correlation_id: Some(format!(
                        "{}test-noop",
                        vibex_core::BOT_NOOP_CORRELATION_PREFIX
                    )),
                    redaction_state: TimelineRedactionState::None,
                    session_title: None,
                });
            }
            let reply = self.reply_text.lock().unwrap().clone();
            events.push(ProviderEvent::agent(TimelinePayload::AgentMessage(
                vibex_core::AgentMessagePayload {
                    text: reply,
                    is_final: true,
                },
            )));
            Ok(ProviderTurnResult {
                stop_reason: None,
                events,
                binding_update: None,
                completed: true,
            })
        }
    }

    #[tokio::test]
    async fn bot_routine_home_session_targets_bound_topic_and_pauses_when_archived() {
        let db_path = temp_db_path("bot-routine-target-topic");
        let provider = Arc::new(ScriptedRoutineProvider::with_reply("Topic check complete."));
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            None,
            vec![(
                vibex_core::AgentId::parse("antigravity").unwrap(),
                provider.clone(),
            )],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default = antigravity_selection(&conn, "gemini-4-neon", Some("high"), Some("code"));
        drop(conn);

        let home_session = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "/tmp/vibex-bot-target-home".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Main Home".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        let side_topic = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "/tmp/vibex-bot-target-side".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Release Topic".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let conn = harness.open_migrated().unwrap();
        let bot = insert_bot_with_home(
            &conn,
            "target-topic-bot",
            Some(bot_default),
            Some(home_session.id.clone()),
        );
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: side_topic.id.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: 100,
            },
        )
        .unwrap();
        let task = insert_bot_routine_task(
            &conn,
            &bot.id,
            "Release check",
            "Check release blockers",
            vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
            1_000,
        );
        let bound_target = vibex_core::ScheduledTaskTarget::BotRoutine {
            bot_id: bot.id.clone(),
            mode: vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
            precheck: vibex_core::ScheduledTaskPrecheckKind::None,
            target_session_id: Some(side_topic.id.clone()),
            delivery_session_id: None,
        };
        vibex_db::set_scheduled_task_target(&conn, &task.id, &bound_target).unwrap();
        drop(conn);

        // 1. Active bound side topic is executed in-place (not home_session).
        let first = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(first.succeeded, 1);
        assert_eq!(first.outcomes[0].session_id, Some(side_topic.id.clone()));
        assert_eq!(provider.captured().len(), 1);
        assert_eq!(provider.captured()[0].0, side_topic.id);

        // 2. Archive the bound side topic and schedule another due task targeting it:
        //    scheduler must skip & auto-pause without falling back to home_session or spawning a ghost session.
        let conn = harness.open_migrated().unwrap();
        vibex_db::SessionRepository::archive(&conn, &side_topic.id).unwrap();
        let archived_task = insert_bot_routine_task(
            &conn,
            &bot.id,
            "Archived topic check",
            "Should skip",
            vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
            2_000,
        );
        vibex_db::set_scheduled_task_target(&conn, &archived_task.id, &bound_target).unwrap();
        drop(conn);

        let second = ScheduledTaskRunner::new(&harness)
            .tick(2_000)
            .await
            .unwrap();
        assert_eq!(second.skipped, 1);
        assert_eq!(second.succeeded, 0);
        assert_eq!(
            second.outcomes[0].error_code.as_deref(),
            Some("scheduler/routine_target_session_unavailable")
        );
        assert_eq!(provider.captured().len(), 1);

        let conn = harness.open_migrated().unwrap();
        let stored = ScheduledTaskRepository::get(&conn, &archived_task.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, ScheduledTaskStatus::Paused);

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn bot_routine_fresh_session_delivers_substantive_output_and_suppresses_quiet_or_noop() {
        let db_path = temp_db_path("bot-routine-fresh-delivery");
        let provider = Arc::new(ScriptedRoutineProvider::with_reply(
            "Found 2 flaky tests in CI.",
        ));
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            None,
            vec![(
                vibex_core::AgentId::parse("antigravity").unwrap(),
                provider.clone(),
            )],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default = antigravity_selection(&conn, "gemini-4-neon", Some("high"), Some("code"));
        drop(conn);

        let delivery_topic = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "/tmp/vibex-bot-delivery-topic".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("CI Alerts".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let conn = harness.open_migrated().unwrap();
        let bot = insert_bot_with_home(
            &conn,
            "fresh-delivery-bot",
            Some(bot_default),
            Some(delivery_topic.id.clone()),
        );
        let delivery_target = vibex_core::ScheduledTaskTarget::BotRoutine {
            bot_id: bot.id.clone(),
            mode: vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            precheck: vibex_core::ScheduledTaskPrecheckKind::None,
            target_session_id: None,
            delivery_session_id: Some(delivery_topic.id.clone()),
        };

        let mut notifications = harness.subscribe_notifications();

        // 1. Substantive output is delivered to delivery_session_id without triggering a second turn.
        let task_substantive = insert_bot_routine_task(
            &conn,
            &bot.id,
            "CI Watch",
            "Inspect CI health",
            vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            1_000,
        );
        vibex_db::set_scheduled_task_target(&conn, &task_substantive.id, &delivery_target).unwrap();
        drop(conn);

        let r1 = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(r1.succeeded, 1);
        assert_ne!(r1.outcomes[0].session_id, Some(delivery_topic.id.clone()));
        assert_eq!(provider.captured().len(), 1);

        let page1 = harness
            .fetch_timeline(FetchTimelineRequest {
                session_id: delivery_topic.id.clone(),
                after_sequence: Some(0),
                before_sequence: None,
                limit: 50,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        let delivered_msgs: Vec<String> = page1
            .items
            .iter()
            .filter_map(|item| match &item.payload {
                TimelinePayload::AgentMessage(msg) => Some(msg.text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(delivered_msgs.len(), 1);
        assert!(delivered_msgs[0].contains("Routine: CI Watch"));
        assert!(delivered_msgs[0].contains("Found 2 flaky tests in CI."));

        // Only the delivered Home topic raises a completion notification — never the isolated RoutineRun.
        let delivered_notif = notifications
            .try_recv()
            .expect("substantive routine delivery notifies bound delivery topic");
        assert_eq!(delivered_notif.session_id, delivery_topic.id);
        assert_eq!(
            delivered_notif.kind,
            vibex_core::AgentNotificationKind::TurnCompleted
        );
        assert!(matches!(
            notifications.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        // 2. [[QUIET]] output is suppressed (no new message delivered).
        provider.set_reply("[[QUIET]]");
        let conn = harness.open_migrated().unwrap();
        let task_quiet = insert_bot_routine_task(
            &conn,
            &bot.id,
            "CI Watch Quiet",
            "Inspect CI health",
            vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            2_000,
        );
        vibex_db::set_scheduled_task_target(&conn, &task_quiet.id, &delivery_target).unwrap();
        drop(conn);

        let r2 = ScheduledTaskRunner::new(&harness)
            .tick(2_000)
            .await
            .unwrap();
        assert_eq!(r2.succeeded, 1);
        assert!(
            matches!(
                notifications.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "[[QUIET]] routine run must not emit any notification"
        );

        // 3. vibex_bot_noop notice suppresses delivery even when assistant emits a closing note.
        provider.set_reply("Nothing to report.");
        provider.set_emit_noop(true);
        let conn = harness.open_migrated().unwrap();
        let task_noop = insert_bot_routine_task(
            &conn,
            &bot.id,
            "CI Watch Noop",
            "Inspect CI health",
            vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            3_000,
        );
        vibex_db::set_scheduled_task_target(&conn, &task_noop.id, &delivery_target).unwrap();
        drop(conn);

        let r3 = ScheduledTaskRunner::new(&harness)
            .tick(3_000)
            .await
            .unwrap();
        assert_eq!(r3.succeeded, 1);
        assert!(
            matches!(
                notifications.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "vibex_bot_noop routine run must not emit any notification"
        );

        let page_after = harness
            .fetch_timeline(FetchTimelineRequest {
                session_id: delivery_topic.id.clone(),
                after_sequence: Some(0),
                before_sequence: None,
                limit: 50,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .unwrap();
        let total_delivered = page_after
            .items
            .iter()
            .filter(|item| matches!(&item.payload, TimelinePayload::AgentMessage(_)))
            .count();
        assert_eq!(
            total_delivered, 1,
            "quiet and noop runs must not post to delivery_session_id"
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn bot_routine_prompt_context_populates_active_workers_and_authorized_forge_repos() {
        let db_path = temp_db_path("bot-routine-prompt-context");
        let provider = Arc::new(ScriptedRoutineProvider::with_reply("All good."));
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            None,
            vec![(
                vibex_core::AgentId::parse("antigravity").unwrap(),
                provider.clone(),
            )],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default = antigravity_selection(&conn, "gemini-4-neon", Some("high"), Some("code"));
        drop(conn);

        let home_session = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "/tmp/vibex-bot-ctx-home".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Context Home".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let mut conn = harness.open_migrated().unwrap();
        let bot = insert_bot_with_home(
            &conn,
            "ctx-bot",
            Some(bot_default),
            Some(home_session.id.clone()),
        );
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: home_session.id.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: true,
                created_at_ms: 100,
            },
        )
        .unwrap();

        // Seed an active (non-terminal) worker delegation under the Bot's home session.
        let now = unix_timestamp_ms();
        let delegation = vibex_core::AgentDelegation::single_turn_legacy(
            home_session.id.clone(),
            "ctx-worker-key",
            "Refactor auth middleware",
            "Refactor auth",
            Some(vibex_core::AgentId::parse("antigravity").unwrap()),
            vibex_core::AgentDelegationStatus::Running,
            now,
        );
        vibex_db::AgentDelegationRepository::reserve_or_get(&mut conn, &delegation, 16).unwrap();

        // Seed an authorized Forge repo grant for the Bot.
        vibex_db::ForgeStewardRepository::upsert_bot_repo_grant(
            &conn,
            &bot.id,
            "github.com/vibex-ai/vibex",
            vibex_core::ForgeRepoAccessLevel::PolicyAutoWrite,
        )
        .unwrap();

        insert_bot_routine_task(
            &conn,
            &bot.id,
            "Context check",
            "Review active work",
            vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
            1_000,
        );
        drop(conn);

        let tick = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(tick.succeeded, 1);

        let captured = provider.captured();
        assert_eq!(captured.len(), 1);
        let prompt_ctx = captured[0]
            .1
            .as_deref()
            .expect("routine turn must include assembled BotPromptContext");
        assert!(
            prompt_ctx.contains("<vibex_bot_active_workers>")
                && prompt_ctx.contains("Refactor auth middleware"),
            "BotPromptContext must include active_workers; got: {prompt_ctx}"
        );
        assert!(
            prompt_ctx.contains("<vibex_bot_forge_repos>")
                && prompt_ctx.contains("github.com/vibex-ai/vibex"),
            "BotPromptContext must include authorized_forge_repos; got: {prompt_ctx}"
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn bot_routine_fresh_session_skips_before_llm_and_notifies_home_when_delivery_topic_archived()
     {
        let db_path = temp_db_path("bot-routine-delivery-precheck");
        let provider = Arc::new(ScriptedRoutineProvider::with_reply("Should never run."));
        let harness = crate::test_support::TestRuntimeHarness::with_routes(
            &db_path,
            None,
            vec![(
                vibex_core::AgentId::parse("antigravity").unwrap(),
                provider.clone(),
            )],
        );

        let conn = harness.open_migrated().unwrap();
        let bot_default = antigravity_selection(&conn, "gemini-4-neon", Some("high"), Some("code"));
        drop(conn);

        let home_session = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "~/tmp/vibex-bot-delivery-precheck-home".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Main Home".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();
        let archived_delivery = harness
            .create_session(CreateAgentSessionRequest {
                session_id: None,
                defer_runtime_materialization: false,
                runtime: bot_default.clone(),
                workspace_root: "~/tmp/vibex-bot-delivery-precheck-side".to_string(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title: Some("Archived Delivery".to_string()),
                safety: None,
                tools: Default::default(),
                side_chat_parent_session_id: None,
            })
            .await
            .unwrap();

        let conn = harness.open_migrated().unwrap();
        let bot = insert_bot_with_home(
            &conn,
            "delivery-precheck-bot",
            Some(bot_default),
            Some(home_session.id.clone()),
        );
        vibex_db::BotSessionRepository::link(
            &conn,
            &vibex_core::BotSessionLink {
                bot_id: bot.id.clone(),
                session_id: archived_delivery.id.clone(),
                kind: vibex_core::BotSessionKind::Home,
                external_ref: None,
                is_home: false,
                created_at_ms: 100,
            },
        )
        .unwrap();
        vibex_db::SessionRepository::archive(&conn, &archived_delivery.id).unwrap();

        let task = insert_bot_routine_task(
            &conn,
            &bot.id,
            "CI Patrol",
            "Check CI",
            vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            1_000,
        );
        let delivery_target = vibex_core::ScheduledTaskTarget::BotRoutine {
            bot_id: bot.id.clone(),
            mode: vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
            precheck: vibex_core::ScheduledTaskPrecheckKind::None,
            target_session_id: None,
            delivery_session_id: Some(archived_delivery.id.clone()),
        };
        vibex_db::set_scheduled_task_target(&conn, &task.id, &delivery_target).unwrap();
        drop(conn);

        let tick = ScheduledTaskRunner::new(&harness)
            .tick(1_000)
            .await
            .unwrap();
        assert_eq!(tick.skipped, 1);
        assert_eq!(tick.succeeded, 0);
        assert_eq!(
            tick.outcomes[0].error_code.as_deref(),
            Some("scheduler/routine_delivery_session_unavailable")
        );
        // Zero tokens: provider must never be invoked.
        assert!(provider.captured().is_empty());

        let conn = harness.open_migrated().unwrap();
        let stored = ScheduledTaskRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.status, ScheduledTaskStatus::Paused);

        let home_page =
            vibex_db::TimelineRepository::fetch_before(&conn, &home_session.id, None, 20).unwrap();
        assert!(
            home_page.items.iter().any(|item| matches!(
                &item.payload,
                TimelinePayload::SystemNotice(notice)
                    if notice.message.contains("CI Patrol") && notice.message.contains("delivery")
            )),
            "home session must be notified when scheduler auto-pauses a routine"
        );

        cleanup_db(db_path);
    }

    #[tokio::test]
    async fn run_task_now_executes_manual_run_and_preserves_paused_status() {
        let db_path = temp_db_path("run-task-now-manual");
        let harness = test_manager(&db_path);
        let schedule = ScheduledTaskSchedule::Interval(ScheduledTaskIntervalSchedule {
            every_seconds: 3600,
            start_at_ms: 10_000,
            end_at_ms: None,
        });
        let task = insert_task(
            &db_path,
            "Manual Check",
            "Run quick check",
            schedule,
            Some(999_999_999),
        );
        {
            let conn = harness.open_migrated().unwrap();
            ScheduledTaskRepository::pause(&conn, &task.id).unwrap();
        }

        let outcome = ScheduledTaskRunner::new(&harness)
            .run_task_now(&task.id, 20_000)
            .await
            .unwrap();
        assert_eq!(outcome.task_id, task.id);
        assert_eq!(outcome.status, ScheduledTaskRunStatus::Succeeded);

        let conn = harness.open_migrated().unwrap();
        let reloaded = ScheduledTaskRepository::get(&conn, &task.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            reloaded.status,
            ScheduledTaskStatus::Paused,
            "manual run on a paused routine must preserve its paused state"
        );
        let runs = ScheduledTaskRepository::list_runs(
            &conn,
            vibex_core::ScheduledTaskRunListRequest {
                task_id: Some(task.id.clone()),
                session_id: None,
                status: None,
                limit: Some(5),
            },
        )
        .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].trigger, vibex_core::ScheduledTaskRunTrigger::Manual);

        // Soft-deleted tasks are excluded by `get` and must be rejected cleanly
        ScheduledTaskRepository::soft_delete(&conn, &task.id).unwrap();
        drop(conn);
        let err = ScheduledTaskRunner::new(&harness)
            .run_task_now(&task.id, 30_000)
            .await
            .unwrap_err();
        assert_eq!(err.code, "scheduler/task_not_found");

        cleanup_db(db_path);
    }

    fn insert_task(
        db_path: &std::path::Path,
        title: &str,
        prompt: &str,
        schedule: ScheduledTaskSchedule,
        next_run_at_ms: Option<i64>,
    ) -> ScheduledTask {
        let mut conn = open_database(db_path).unwrap();
        apply_migrations(&mut conn).unwrap();
        ScheduledTaskRepository::create(
            &conn,
            ScheduledTaskCreateRequest {
                title: title.to_string(),
                prompt: prompt.to_string(),
                project_id: None,
                workspace_id: None,
                workspace_root: format!("/tmp/vibex-agent-scheduler-{title}"),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                provider_kind: ProviderKind::Codex,
                provider_profile_id: None,
                schedule,
                safety: None,
                next_run_at_ms,
            },
        )
        .unwrap()
    }

    fn test_manager(path: &std::path::Path) -> crate::test_support::TestRuntimeHarness {
        crate::test_support::TestRuntimeHarness::new(
            path,
            vibex_core::AgentId::parse("codex").unwrap(),
            Arc::new(TestAgentProvider),
        )
    }

    fn temp_db_path(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "vibex-agent-scheduler-{label}-{}.db",
            RequestId::new().as_str()
        ))
    }

    fn cleanup_db(path: std::path::PathBuf) {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }
}
