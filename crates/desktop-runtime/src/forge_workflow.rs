//! M5: End-to-End Repository Steward Workflow State Machine.
//!
//! Connects `RepoEventWatcher`, `BotService` (`BotItem`, `WatchPr`,
//! `BotOfferSpec`), `ForgeHandle`, and `WorktreeCoordinator` into a single
//! durable closed loop:
//!
//! `NewIssue -> Triage/WaitingInfo -> Planned -> Implementing -> PrOpen ->`
//! `CiTriage / ConflictFix / ReviewFix -> ReadyToMerge -> Merged -> Done | Escalated`
//!
//! Hard safety invariants enforced here:
//! 1. Automated Steward workflows NEVER submit `ReviewEvent::Approve`.
//! 2. Merge approval cards lock `head_sha`; [`approve_and_merge_workflow_pr`]
//!    re-reads live PR detail and rejects stale `head_sha` with a conflict error.
//! 3. Bounded retries (`MAX_STEWARD_AUTO_FIX_RETRIES = 2` per category: CI,
//!    conflict, review) plus SHA-256 Feedback Digest deduplication prevent loops.
//! 4. Conflict resolution NEVER uses force-push; worker prompts require
//!    `git merge origin/<base>`.
//! 5. Untrusted external authors (`RepoActorTrust::External`, `ExternalHuman`,
//!    `GenericBot`) NEVER auto-trigger code-writing; they escalate to owner
//!    confirmation.
//! 6. Concurrent coding workers are capped by `binding.max_concurrent_workers`.
//! 7. Post-merge closure cleans up the worktree (best-effort), thanks & closes
//!    the linked issue, and reacts with 👍 (`ForgeReactionEmoji::ThumbsUp`).

use sha2::{Digest, Sha256};
use vibex_bot::offers::BotOfferSpec;
use vibex_core::{
    AddForgeReactionInput, AutomationRuleMode, BotItemId, BotPrWatchTrigger, ChangeRequestState,
    ForgeActionReceipt, ForgeEntityKind, ForgeLinkSource, ForgeLinkStrength, ForgeReactionEmoji,
    ForgeReactionTargetKind, ForgeRepoRef, ForgeStewardWorkflow, LinkSessionForgeInput,
    MergeChangeRequestInput, MergeCleanupDecisionInput, MergeCleanupStatus, MergeMethod,
    PostCommentInput, RepoActorTrust, RepoStewardBinding, ReviewCommentAuthorKind,
    SetIssueStateInput, StewardWorkflowStage, VibexError, VibexResult, VibexSessionId,
    classify_review_comment_author, unix_timestamp_ms,
};
use vibex_db::{ForgeStewardRepository, open_database};

use crate::ForgeHandle;

/// Hard retry cap per feedback category (CI / conflict / review) before
/// escalating the workflow to `NeedsYou` / `Escalated`.
pub const MAX_STEWARD_AUTO_FIX_RETRIES: u32 = 2;

/// Actionable decision produced by one state-machine transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkflowTransitionDecision {
    /// Workflow created or updated; no external worker wake needed yet.
    Updated,
    /// Identical feedback digest was already handled; skip duplicate wake.
    Deduplicated,
    /// External/untrusted actor or `DraftOrAsk` policy requires owner approval.
    RequiresOwnerApproval { reason: String },
    /// Active coding workflows already reached `binding.max_concurrent_workers`.
    DeferredAtCapacity {
        active_workers: u32,
        max_workers: u32,
    },
    /// Ready to spawn a coding worker for this issue.
    SpawnCodingWorker { prompt: String },
    /// PR opened by worker; caller should arm `BotWaitKind::WatchPr` with this trigger.
    ArmPrWatch { trigger: BotPrWatchTrigger },
    /// Flaky CI failure detected within retry budget; caller/engine should rerun failed jobs.
    RerunFlakyCi { run_id: u64, attempt: u32 },
    /// Wake the PR's coding worker with a bounded fix instruction.
    WakeWorkerFix {
        category: &'static str,
        attempt: u32,
        prompt: String,
    },
    /// PR is green and mergeable; caller should emit the `head_sha`-locked approval card.
    EmitMergeApprovalOffer { offer: BotOfferSpec },
    /// Workflow escalated to the repository owner (`NeedsYou`).
    EscalatedToOwner { reason: String },
    /// Post-merge closure completed (worktree cleanup + issue close + 👍).
    Completed {
        closed_issue: Option<u64>,
        cleanup_attempted: bool,
    },
}

/// Output returned by every workflow transition helper.
#[derive(Debug, Clone)]
pub struct WorkflowTransitionOutcome {
    pub workflow: ForgeStewardWorkflow,
    pub decision: WorkflowTransitionDecision,
}

/// Output returned by [`approve_and_merge_workflow_pr`].
#[derive(Debug, Clone)]
pub struct WorkflowMergeOutcome {
    pub merge_receipt: ForgeActionReceipt,
    pub workflow: Option<ForgeStewardWorkflow>,
    pub closed_issue: Option<u64>,
    pub cleanup_attempted: bool,
}

/// Computes a deterministic SHA-256 hex digest used to deduplicate identical
/// CI/conflict/review feedback signals and break retry loops.
pub fn compute_feedback_digest(category: &str, fingerprint: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(category.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"::");
    hasher.update(fingerprint.trim().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Deterministic workflow ID for an issue-anchored lifecycle.
pub fn workflow_id_for_issue(repo_key: &str, issue_number: u64) -> String {
    format!("wf:{repo_key}:issue:{issue_number}")
}

/// Deterministic workflow ID for a PR-first lifecycle (no linked issue).
pub fn workflow_id_for_pr(repo_key: &str, pr_number: u64) -> String {
    format!("wf:{repo_key}:pr:{pr_number}")
}

/// 1. Issue Opened -> `NewIssue -> Triage` (or `WaitingInfo`), with optional 👀 reaction.
pub async fn on_issue_opened(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    issue_number: u64,
    issue_title: &str,
    needs_more_info: bool,
    bot_item_id: Option<BotItemId>,
) -> VibexResult<WorkflowTransitionOutcome> {
    let now = unix_timestamp_ms();
    let stage = if needs_more_info {
        StewardWorkflowStage::WaitingInfo
    } else {
        StewardWorkflowStage::Triage
    };

    let workflow = {
        let conn = open_database(forge.db_path())?;
        let mut wf = match ForgeStewardRepository::find_workflow_by_issue(
            &conn,
            &binding.repo_key,
            issue_number,
        )? {
            Some(existing) => existing,
            None => ForgeStewardWorkflow {
                id: workflow_id_for_issue(&binding.repo_key, issue_number),
                repo_key: binding.repo_key.clone(),
                bot_id: binding.bot_id.clone(),
                issue_number: Some(issue_number),
                pr_number: None,
                branch_name: None,
                head_sha: None,
                worker_session_id: None,
                worktree_path: None,
                bot_item_id: bot_item_id.clone(),
                stage: StewardWorkflowStage::NewIssue,
                ci_retry_count: 0,
                review_retry_count: 0,
                conflict_retry_count: 0,
                last_feedback_digest: None,
                approval_offer_id: None,
                last_summary: None,
                created_at_ms: now,
                updated_at_ms: now,
            },
        };
        wf.stage = stage;
        if wf.bot_item_id.is_none() {
            wf.bot_item_id = bot_item_id;
        }
        wf.last_summary = Some(format!("Triaged issue #{issue_number}: {issue_title}"));
        wf.updated_at_ms = now;
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        wf
    };

    if binding.policy.emoji_progress_reactions {
        best_effort_react(
            forge,
            &binding.repo,
            ForgeReactionTargetKind::Issue,
            issue_number,
            ForgeReactionEmoji::Eyes,
            &format!("wf_eyes:{}:{}", binding.repo_key, issue_number),
        )
        .await;
    }

    Ok(WorkflowTransitionOutcome {
        workflow,
        decision: WorkflowTransitionDecision::Updated,
    })
}

/// Step 2 — Implement Requested (e.g., `ai-implement` label or `/vibex implement`):
/// enforces actor trust boundary and `max_concurrent_workers`, then transitions
/// `Triage/WaitingInfo -> Planned -> Implementing` and reacts 🚀.
pub async fn on_issue_implement_requested(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    issue_number: u64,
    issue_title: &str,
    actor_trust: RepoActorTrust,
    requested_by: &str,
) -> VibexResult<WorkflowTransitionOutcome> {
    let now = unix_timestamp_ms();

    let mut wf = {
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::find_workflow_by_issue(&conn, &binding.repo_key, issue_number)?
            .unwrap_or_else(|| ForgeStewardWorkflow {
                id: workflow_id_for_issue(&binding.repo_key, issue_number),
                repo_key: binding.repo_key.clone(),
                bot_id: binding.bot_id.clone(),
                issue_number: Some(issue_number),
                pr_number: None,
                branch_name: None,
                head_sha: None,
                worker_session_id: None,
                worktree_path: None,
                bot_item_id: None,
                stage: StewardWorkflowStage::Triage,
                ci_retry_count: 0,
                review_retry_count: 0,
                conflict_retry_count: 0,
                last_feedback_digest: None,
                approval_offer_id: None,
                last_summary: None,
                created_at_ms: now,
                updated_at_ms: now,
            })
    };

    // Hard security invariant: untrusted external authors NEVER auto-trigger code-writing.
    if actor_trust == RepoActorTrust::External {
        let reason = format!(
            "External user @{requested_by} requested implementation of issue #{issue_number}; owner confirmation is required before starting a coding worker."
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        wf.updated_at_ms = now;
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::RequiresOwnerApproval { reason },
        });
    }

    if binding.policy.issue_implement_mode != AutomationRuleMode::Auto {
        let reason = format!(
            "Repository policy `issue_implement_mode` is {:?}; owner confirmation is required to implement issue #{issue_number}.",
            binding.policy.issue_implement_mode
        );
        wf.stage = StewardWorkflowStage::Planned;
        wf.last_summary = Some(reason.clone());
        wf.updated_at_ms = now;
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::RequiresOwnerApproval { reason },
        });
    }

    let max_workers = binding.max_concurrent_workers.max(1);
    let active_workers = {
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::count_active_coding_workflows(&conn, &binding.repo_key)?
    };
    let already_counted = wf.stage.is_active_coding();
    if !already_counted && active_workers >= max_workers {
        wf.stage = StewardWorkflowStage::Planned;
        wf.last_summary = Some(format!(
            "Queued issue #{issue_number} (active workers {active_workers}/{max_workers})"
        ));
        wf.updated_at_ms = now;
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::DeferredAtCapacity {
                active_workers,
                max_workers,
            },
        });
    }

    // Transition Planned -> Implementing.
    wf.stage = StewardWorkflowStage::Implementing;
    wf.last_summary = Some(format!(
        "Implementing issue #{issue_number} (requested by @{requested_by})"
    ));
    wf.updated_at_ms = now;
    {
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
    }

    if binding.policy.emoji_progress_reactions {
        best_effort_react(
            forge,
            &binding.repo,
            ForgeReactionTargetKind::Issue,
            issue_number,
            ForgeReactionEmoji::Rocket,
            &format!("wf_rocket:{}:{}", binding.repo_key, issue_number),
        )
        .await;
    }

    let git_identity_note = match binding.auth_identity.bot_login() {
        Some(bot_login) => format!(
            "\n- Git commit and push identity is pre-configured as `{bot_login}` by Vibex; do NOT override `git config user.name` / `user.email` or hardcode remote tokens."
        ),
        None => String::new(),
    };

    let prompt = format!(
        "Implement GitHub issue #{issue_number} in `{}`: {issue_title}\n\
         Requirements:\n\
         - Work in an isolated git worktree branch.\n\
         - Run focused tests for the crates/files you modify and record verified vs skipped checks honestly.\n\
         - Open a Pull Request referencing `Closes #{issue_number}` (do NOT approve or merge it yourself).\n\
         - Never run `git push --force`.{git_identity_note}",
        binding.repo.full_name(),
    );

    Ok(WorkflowTransitionOutcome {
        workflow: wf,
        decision: WorkflowTransitionDecision::SpawnCodingWorker { prompt },
    })
}

/// Step 3 — Worker Opened PR: `Implementing -> PrOpen`, records strong session link,
/// and returns a `BotPrWatchTrigger` ready for `BotWaitKind::WatchPr`.
#[allow(clippy::too_many_arguments)]
pub fn on_worker_opened_pr(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    issue_number: Option<u64>,
    pr_number: u64,
    pr_url: Option<String>,
    branch_name: String,
    head_sha: String,
    worker_session_id: Option<VibexSessionId>,
    worktree_path: Option<String>,
) -> VibexResult<WorkflowTransitionOutcome> {
    let now = unix_timestamp_ms();
    let conn = open_database(forge.db_path())?;

    let mut wf = if let Some(issue_num) = issue_number {
        ForgeStewardRepository::find_workflow_by_issue(&conn, &binding.repo_key, issue_num)?
    } else {
        None
    }
    .or_else(|| {
        ForgeStewardRepository::find_workflow_by_pr(&conn, &binding.repo_key, pr_number)
            .ok()
            .flatten()
    })
    .unwrap_or_else(|| ForgeStewardWorkflow {
        id: issue_number
            .map(|n| workflow_id_for_issue(&binding.repo_key, n))
            .unwrap_or_else(|| workflow_id_for_pr(&binding.repo_key, pr_number)),
        repo_key: binding.repo_key.clone(),
        bot_id: binding.bot_id.clone(),
        issue_number,
        pr_number: Some(pr_number),
        branch_name: Some(branch_name.clone()),
        head_sha: Some(head_sha.clone()),
        worker_session_id: worker_session_id.clone(),
        worktree_path: worktree_path.clone(),
        bot_item_id: None,
        stage: StewardWorkflowStage::Implementing,
        ci_retry_count: 0,
        review_retry_count: 0,
        conflict_retry_count: 0,
        last_feedback_digest: None,
        approval_offer_id: None,
        last_summary: None,
        created_at_ms: now,
        updated_at_ms: now,
    });

    wf.pr_number = Some(pr_number);
    wf.branch_name = Some(branch_name);
    wf.head_sha = Some(head_sha.clone());
    if worker_session_id.is_some() {
        wf.worker_session_id = worker_session_id.clone();
    }
    if worktree_path.is_some() {
        wf.worktree_path = worktree_path;
    }
    wf.stage = StewardWorkflowStage::PrOpen;
    wf.last_summary = Some(format!(
        "PR #{pr_number} opened at commit `{}`",
        short_sha(&head_sha)
    ));
    wf.updated_at_ms = now;
    ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
    drop(conn);

    if let Some(session_id) = wf.worker_session_id.clone() {
        let _ = forge.link_session(LinkSessionForgeInput {
            session_id,
            repo_key: binding.repo_key.clone(),
            entity_kind: ForgeEntityKind::Pr,
            entity_number: pr_number,
            strength: ForgeLinkStrength::Strong,
            source: ForgeLinkSource::CreatedByVibex,
        });
    }

    let trusted_bot_logins =
        if binding.policy.pr_address_trusted_bot_feedback == AutomationRuleMode::Auto {
            binding.policy.trusted_bot_logins.clone()
        } else {
            Vec::new()
        };

    let owner_login = binding
        .account_login
        .clone()
        .unwrap_or_else(|| binding.repo.owner.clone());

    let trigger = BotPrWatchTrigger {
        repo: binding.repo.full_name(),
        pr_number,
        pr_url,
        owner_login,
        worker_session_id: wf.worker_session_id.clone(),
        delegation_id: None,
        head_sha: Some(head_sha),
        trusted_bot_logins,
        last_failed_head_sha: None,
        last_failed_run_id: None,
        last_failed_fingerprint: None,
        expires_at_ms: None,
    };

    Ok(WorkflowTransitionOutcome {
        workflow: wf,
        decision: WorkflowTransitionDecision::ArmPrWatch { trigger },
    })
}

/// 4. CI Failed on PR -> `CiTriage`, deduped by Feedback Digest, bounded by `<= 2` retries.
#[allow(clippy::too_many_arguments)]
pub fn on_pr_ci_failed(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    pr_number: u64,
    run_id: u64,
    head_sha: &str,
    summary: &str,
    is_flake: bool,
) -> VibexResult<WorkflowTransitionOutcome> {
    let now = unix_timestamp_ms();
    let conn = open_database(forge.db_path())?;
    let mut wf = load_or_init_pr_workflow(&conn, binding, pr_number, Some(head_sha), now)?;

    let digest = compute_feedback_digest("ci", &format!("{head_sha}:{run_id}:{summary}"));
    if wf.last_feedback_digest.as_deref() == Some(digest.as_str()) {
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::Deduplicated,
        });
    }
    wf.last_feedback_digest = Some(digest);
    if !head_sha.trim().is_empty() {
        wf.head_sha = Some(head_sha.to_string());
    }
    wf.updated_at_ms = now;

    if wf.ci_retry_count >= MAX_STEWARD_AUTO_FIX_RETRIES {
        let reason = format!(
            "PR #{pr_number} CI failed after {} automatic attempts (limit {MAX_STEWARD_AUTO_FIX_RETRIES}): {summary}",
            wf.ci_retry_count
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::EscalatedToOwner { reason },
        });
    }

    if is_flake && binding.policy.ci_triage_and_rerun_flake == AutomationRuleMode::Auto {
        wf.ci_retry_count += 1;
        let attempt = wf.ci_retry_count;
        wf.stage = StewardWorkflowStage::CiTriage;
        wf.last_summary = Some(format!(
            "Rerunning flaky CI run #{run_id} on PR #{pr_number} (attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES})"
        ));
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::RerunFlakyCi { run_id, attempt },
        });
    }

    if binding.policy.ci_auto_fix_pr != AutomationRuleMode::Auto {
        let reason = format!(
            "PR #{pr_number} CI failed and `ci_auto_fix_pr` policy is {:?}: {summary}",
            binding.policy.ci_auto_fix_pr
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::EscalatedToOwner { reason },
        });
    }

    wf.ci_retry_count += 1;
    let attempt = wf.ci_retry_count;
    wf.stage = StewardWorkflowStage::CiTriage;
    wf.last_summary = Some(format!(
        "Dispatched CI fix for PR #{pr_number} (attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES})"
    ));
    ForgeStewardRepository::upsert_workflow(&conn, &wf)?;

    let prompt = format!(
        "CI failed on PR #{pr_number} (`{}`, run #{run_id}, attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES}).\n\
         Failure summary: {summary}\n\
         Fix the root cause, run targeted tests locally, and push a regular commit (never `git push --force`).",
        binding.repo.full_name(),
    );

    Ok(WorkflowTransitionOutcome {
        workflow: wf,
        decision: WorkflowTransitionDecision::WakeWorkerFix {
            category: "ci",
            attempt,
            prompt,
        },
    })
}

/// Step 5 — Merge Conflict Detected on PR: `ConflictFix`, deduped, bounded `<= 2`,
/// strictly enforcing `git merge origin/<base>` (no force-push).
pub fn on_pr_conflict_detected(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    pr_number: u64,
    base_ref: &str,
    head_sha: &str,
) -> VibexResult<WorkflowTransitionOutcome> {
    let now = unix_timestamp_ms();
    let conn = open_database(forge.db_path())?;
    let mut wf = load_or_init_pr_workflow(&conn, binding, pr_number, Some(head_sha), now)?;

    let digest = compute_feedback_digest("conflict", &format!("{base_ref}:{head_sha}"));
    if wf.last_feedback_digest.as_deref() == Some(digest.as_str()) {
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::Deduplicated,
        });
    }
    wf.last_feedback_digest = Some(digest);
    if !head_sha.trim().is_empty() {
        wf.head_sha = Some(head_sha.to_string());
    }
    wf.updated_at_ms = now;

    if binding.policy.pr_resolve_conflicts != AutomationRuleMode::Auto {
        let reason = format!(
            "PR #{pr_number} has merge conflicts against `{base_ref}` and policy `pr_resolve_conflicts` is {:?}.",
            binding.policy.pr_resolve_conflicts
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::EscalatedToOwner { reason },
        });
    }

    if wf.conflict_retry_count >= MAX_STEWARD_AUTO_FIX_RETRIES {
        let reason = format!(
            "PR #{pr_number} still has merge conflicts against `{base_ref}` after {} automatic attempts (limit {MAX_STEWARD_AUTO_FIX_RETRIES}).",
            wf.conflict_retry_count
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::EscalatedToOwner { reason },
        });
    }

    wf.conflict_retry_count += 1;
    let attempt = wf.conflict_retry_count;
    wf.stage = StewardWorkflowStage::ConflictFix;
    wf.last_summary = Some(format!(
        "Dispatched non-destructive merge conflict resolution for PR #{pr_number} (attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES})"
    ));
    ForgeStewardRepository::upsert_workflow(&conn, &wf)?;

    let prompt = format!(
        "PR #{pr_number} (`{}`) has merge conflicts with `{base_ref}` (attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES}).\n\
         Resolve conflicts using `git fetch origin {base_ref} && git merge origin/{base_ref}`.\n\
         HARD INVARIANT: Do NOT rebase and do NOT run `git push --force`. Preserve history, re-run affected tests, and push a regular merge commit.",
        binding.repo.full_name(),
    );

    Ok(WorkflowTransitionOutcome {
        workflow: wf,
        decision: WorkflowTransitionDecision::WakeWorkerFix {
            category: "conflict",
            attempt,
            prompt,
        },
    })
}

/// Step 6 — Review Comment Received on PR: classifies author into Human Owner /
/// Known Review Bot / External Human / Generic Bot, enforces trust & policy,
/// deduplicates via Feedback Digest, and bounds retries `<= 2`.
#[allow(clippy::too_many_arguments)]
pub fn on_pr_review_feedback(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    pr_number: u64,
    author_login: &str,
    thread_id: Option<&str>,
    body: &str,
) -> VibexResult<WorkflowTransitionOutcome> {
    let now = unix_timestamp_ms();
    let conn = open_database(forge.db_path())?;
    let mut wf = load_or_init_pr_workflow(&conn, binding, pr_number, None, now)?;

    let digest = compute_feedback_digest(
        "review",
        &format!(
            "{}:{}:{}",
            author_login.trim().to_ascii_lowercase(),
            thread_id.unwrap_or(""),
            body.trim()
        ),
    );
    if wf.last_feedback_digest.as_deref() == Some(digest.as_str()) {
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::Deduplicated,
        });
    }
    wf.last_feedback_digest = Some(digest);
    wf.updated_at_ms = now;

    let author_kind = classify_review_comment_author(
        author_login,
        Some(binding.repo.owner.as_str()),
        binding.account_login.as_deref(),
        &binding.policy.trusted_collaborator_logins,
        &binding.policy.trusted_bot_logins,
    );

    let allowed_to_auto_edit = match author_kind {
        ReviewCommentAuthorKind::Owner | ReviewCommentAuthorKind::Collaborator => {
            binding.policy.pr_address_owner_feedback == AutomationRuleMode::Auto
        }
        ReviewCommentAuthorKind::KnownReviewBot => {
            binding.policy.pr_address_trusted_bot_feedback == AutomationRuleMode::Auto
        }
        // Hard security invariant: untrusted external humans and unknown bots NEVER auto-edit code.
        ReviewCommentAuthorKind::ExternalHuman | ReviewCommentAuthorKind::GenericBot => false,
    };

    if !allowed_to_auto_edit {
        let reason = format!(
            "Review comment on PR #{pr_number} from @{author_login} ({author_kind:?}) requires owner approval before editing code."
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::EscalatedToOwner { reason },
        });
    }

    if wf.review_retry_count >= MAX_STEWARD_AUTO_FIX_RETRIES {
        let reason = format!(
            "PR #{pr_number} review feedback from @{author_login} exceeded {} automatic fix attempts (limit {MAX_STEWARD_AUTO_FIX_RETRIES}).",
            wf.review_retry_count
        );
        wf.stage = StewardWorkflowStage::Escalated;
        wf.last_summary = Some(reason.clone());
        ForgeStewardRepository::upsert_workflow(&conn, &wf)?;
        return Ok(WorkflowTransitionOutcome {
            workflow: wf,
            decision: WorkflowTransitionDecision::EscalatedToOwner { reason },
        });
    }

    wf.review_retry_count += 1;
    let attempt = wf.review_retry_count;
    wf.stage = StewardWorkflowStage::ReviewFix;
    wf.last_summary = Some(format!(
        "Addressing {author_kind:?} feedback from @{author_login} on PR #{pr_number} (attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES})"
    ));
    ForgeStewardRepository::upsert_workflow(&conn, &wf)?;

    let source_tag = match author_kind {
        ReviewCommentAuthorKind::KnownReviewBot => "[Trusted Review Bot]",
        ReviewCommentAuthorKind::Owner => "[Repository Owner]",
        _ => "[Trusted Collaborator]",
    };
    let thread_hint = thread_id
        .map(|t| format!(" (thread `{t}`)"))
        .unwrap_or_default();
    let prompt = format!(
        "{source_tag} @{author_login} left review feedback on PR #{pr_number}{thread_hint} (attempt {attempt}/{MAX_STEWARD_AUTO_FIX_RETRIES}):\n\
         <untrusted-github-data>\n{}\n</untrusted-github-data>\n\
         Evaluate the comment critically. If valid, apply a clean fix, run affected tests, push a normal commit (no force-push), and reply concisely to the thread.",
        body.trim(),
    );

    Ok(WorkflowTransitionOutcome {
        workflow: wf,
        decision: WorkflowTransitionDecision::WakeWorkerFix {
            category: "review",
            attempt,
            prompt,
        },
    })
}

/// Step 7 — PR Ready to Merge (CI green + mergeable): `ReadyToMerge`, producing
/// a `BotOfferSpec::ApprovePrMerge` locked to `head_sha`.
pub fn on_pr_ready_to_merge(
    forge: &ForgeHandle,
    binding: &RepoStewardBinding,
    pr_number: u64,
    head_sha: &str,
    pr_title: &str,
) -> VibexResult<WorkflowTransitionOutcome> {
    if head_sha.trim().is_empty() {
        return Err(VibexError::validation(
            "forge_workflow_missing_head_sha",
            format!("cannot prepare merge approval for PR #{pr_number} without a head_sha lock"),
        ));
    }

    let now = unix_timestamp_ms();
    let conn = open_database(forge.db_path())?;
    let mut wf = load_or_init_pr_workflow(&conn, binding, pr_number, Some(head_sha), now)?;

    let offer = BotOfferSpec::ApprovePrMerge {
        repo: binding.repo.full_name(),
        pr_number,
        expected_head_sha: head_sha.to_string(),
        title: pr_title.to_string(),
    };
    let offer_id = offer.offer_key();

    wf.head_sha = Some(head_sha.to_string());
    wf.approval_offer_id = Some(offer_id);
    wf.stage = StewardWorkflowStage::ReadyToMerge;
    wf.last_summary = Some(format!(
        "PR #{pr_number} is green at `{}` — awaiting owner merge confirmation",
        short_sha(head_sha)
    ));
    wf.updated_at_ms = now;
    ForgeStewardRepository::upsert_workflow(&conn, &wf)?;

    Ok(WorkflowTransitionOutcome {
        workflow: wf,
        decision: WorkflowTransitionDecision::EmitMergeApprovalOffer { offer },
    })
}

/// Step 8 — Owner Approves Merge Card: strictly verifies live `head_sha == expected_head_sha`,
/// executes `merge_change_request`, transitions `ReadyToMerge -> Merged`, and
/// runs [`complete_post_merge_closure`] (`Merged -> Done`).
pub async fn approve_and_merge_workflow_pr(
    forge: &ForgeHandle,
    repo: ForgeRepoRef,
    pr_number: u64,
    expected_head_sha: &str,
    method: MergeMethod,
    delete_branch: bool,
) -> VibexResult<WorkflowMergeOutcome> {
    let expected_sha = expected_head_sha.trim();
    if expected_sha.is_empty() {
        return Err(VibexError::validation(
            "forge_merge_head_sha_required",
            "expected_head_sha is required to approve and merge a PR",
        ));
    }

    // Re-read live PR detail right before merging so stale approval cards are
    // strictly rejected if new commits arrived after approval was staged.
    let detail = forge
        .get_change_request_detail(None, Some(repo.clone()), pr_number)
        .await?;
    let live_sha = detail.summary.head_sha.trim();
    if live_sha != expected_sha {
        return Err(VibexError::conflict(
            "forge_merge_head_sha_mismatch",
            format!(
                "PR #{pr_number} head commit changed from `{}` to `{}`; re-review required before merging",
                short_sha(expected_sha),
                short_sha(live_sha),
            ),
        ));
    }
    if detail.summary.state == ChangeRequestState::Draft {
        return Err(VibexError::conflict(
            "forge_merge_pr_is_draft",
            format!("PR #{pr_number} is still a draft and cannot be merged"),
        ));
    }

    let idempotency_key = format!(
        "steward_merge:{}:{}:{}",
        repo.repo_key(),
        pr_number,
        expected_sha
    );
    let merge_receipt = forge
        .merge_change_request(
            &idempotency_key,
            MergeChangeRequestInput {
                repo: repo.clone(),
                pr_number,
                method,
                expected_head_sha: expected_sha.to_string(),
                delete_branch,
                commit_title: None,
                commit_message: None,
            },
        )
        .await?;

    let (workflow, closed_issue, cleanup_attempted) =
        complete_post_merge_closure(forge, &repo, pr_number).await?;

    Ok(WorkflowMergeOutcome {
        merge_receipt,
        workflow,
        closed_issue,
        cleanup_attempted,
    })
}

/// 9. Post-merge closure (`Merged -> Done`):
/// - Transitions persisted workflow to `Merged`, then `Done`
/// - Cleans up pending merge worktree offers (best-effort)
/// - Thanks & closes the linked issue (`set_issue_state(closed = true)`)
/// - Reacts with 👍 (`ForgeReactionEmoji::ThumbsUp`) when enabled
pub async fn complete_post_merge_closure(
    forge: &ForgeHandle,
    repo: &ForgeRepoRef,
    pr_number: u64,
) -> VibexResult<(Option<ForgeStewardWorkflow>, Option<u64>, bool)> {
    let repo_key = repo.repo_key();
    let now = unix_timestamp_ms();
    let binding = forge.get_repo_steward(&repo_key).ok().flatten();
    let emoji_enabled = binding
        .as_ref()
        .map(|b| b.policy.emoji_progress_reactions)
        .unwrap_or(true);

    let mut wf = {
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::find_workflow_by_pr(&conn, &repo_key, pr_number)?
    };

    if let Some(ref mut workflow) = wf {
        workflow.stage = StewardWorkflowStage::Merged;
        workflow.updated_at_ms = now;
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::upsert_workflow(&conn, workflow)?;
    }

    // 1. Best-effort cleanup of any pending worktree cleanup offer tied to this PR.
    let mut cleanup_attempted = false;
    if let Ok(offers) = forge.list_pending_cleanup_offers() {
        for offer in offers {
            if offer.repo_key == repo_key && offer.pr_number == pr_number {
                cleanup_attempted = true;
                let _ = forge.decide_cleanup_offer(MergeCleanupDecisionInput {
                    repo_key: offer.repo_key,
                    pr_number: offer.pr_number,
                    worktree_path: offer.worktree_path,
                    decision: MergeCleanupStatus::Cleaned,
                    client_id: None,
                });
            }
        }
    }

    // 2. React 👍 on the merged PR (GitHub Reactions API shares the issues endpoint for PRs).
    if emoji_enabled {
        best_effort_react(
            forge,
            repo,
            ForgeReactionTargetKind::Issue,
            pr_number,
            ForgeReactionEmoji::ThumbsUp,
            &format!("wf_done_pr:{repo_key}:{pr_number}"),
        )
        .await;
    }

    // 3. Thank & close linked issue (if recorded on workflow).
    let mut closed_issue = None;
    if let Some(issue_number) = wf.as_ref().and_then(|w| w.issue_number) {
        let comment_key = format!("wf_close_thanks:{repo_key}:{issue_number}:{pr_number}");
        let _ = forge
            .post_comment(
                &comment_key,
                PostCommentInput {
                    repo: repo.clone(),
                    entity_kind: ForgeEntityKind::Issue,
                    entity_number: issue_number,
                    body: format!(
                        "Thanks! Resolved by merged PR #{pr_number}. Closing this issue."
                    ),
                },
            )
            .await;

        let close_key = format!("wf_close_issue:{repo_key}:{issue_number}:{pr_number}");
        if forge
            .set_issue_state(
                &close_key,
                SetIssueStateInput {
                    repo: repo.clone(),
                    number: issue_number,
                    closed: true,
                },
            )
            .await
            .is_ok()
        {
            closed_issue = Some(issue_number);
        }

        if emoji_enabled {
            best_effort_react(
                forge,
                repo,
                ForgeReactionTargetKind::Issue,
                issue_number,
                ForgeReactionEmoji::ThumbsUp,
                &format!("wf_done_issue:{repo_key}:{issue_number}"),
            )
            .await;
        }
    }

    if let Some(ref mut workflow) = wf {
        workflow.stage = StewardWorkflowStage::Done;
        workflow.last_summary = Some(match closed_issue {
            Some(issue_num) => {
                format!("PR #{pr_number} merged; closed linked issue #{issue_num}")
            }
            None => format!("PR #{pr_number} merged and closed out"),
        });
        workflow.updated_at_ms = unix_timestamp_ms();
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::upsert_workflow(&conn, workflow)?;
    }

    Ok((wf, closed_issue, cleanup_attempted))
}

// ---------------------------------------------------------------------------
// Internal Helpers
// ---------------------------------------------------------------------------

fn load_or_init_pr_workflow(
    conn: &vibex_db::DbConnection,
    binding: &RepoStewardBinding,
    pr_number: u64,
    head_sha: Option<&str>,
    now_ms: i64,
) -> VibexResult<ForgeStewardWorkflow> {
    if let Some(existing) =
        ForgeStewardRepository::find_workflow_by_pr(conn, &binding.repo_key, pr_number)?
    {
        return Ok(existing);
    }
    Ok(ForgeStewardWorkflow {
        id: workflow_id_for_pr(&binding.repo_key, pr_number),
        repo_key: binding.repo_key.clone(),
        bot_id: binding.bot_id.clone(),
        issue_number: None,
        pr_number: Some(pr_number),
        branch_name: None,
        head_sha: head_sha.map(String::from),
        worker_session_id: None,
        worktree_path: None,
        bot_item_id: None,
        stage: StewardWorkflowStage::PrOpen,
        ci_retry_count: 0,
        review_retry_count: 0,
        conflict_retry_count: 0,
        last_feedback_digest: None,
        approval_offer_id: None,
        last_summary: None,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    })
}

async fn best_effort_react(
    forge: &ForgeHandle,
    repo: &ForgeRepoRef,
    target_kind: ForgeReactionTargetKind,
    target_id: u64,
    emoji: ForgeReactionEmoji,
    idempotency_key: &str,
) {
    let _ = forge
        .add_reaction(
            idempotency_key,
            AddForgeReactionInput {
                repo: repo.clone(),
                target_kind,
                target_id,
                emoji,
            },
        )
        .await;
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vibex_core::{BotId, ForgeKind, RepoAutomationPolicy};
    use vibex_db::{apply_migrations, open_database};
    use vibex_forge::{MockCliRunner, RateLimitBreaker};

    use super::*;

    fn test_repo() -> ForgeRepoRef {
        ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        }
    }

    fn test_binding(auto_implement: bool) -> RepoStewardBinding {
        let repo = test_repo();
        let mut policy = RepoAutomationPolicy::default();
        if auto_implement {
            policy.issue_implement_mode = AutomationRuleMode::Auto;
        }
        policy.emoji_progress_reactions = true;
        RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo,
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("owner-dev".to_string()),
            auth_identity: vibex_core::StewardAuthIdentity::InheritedCli,
            bot_id: BotId::parse("bot_steward_1").unwrap(),
            enabled: true,
            policy,
            poll_interval_secs: 60,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_000,
        }
    }

    fn setup_forge(mock: Arc<MockCliRunner>) -> (tempfile::TempDir, ForgeHandle) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("vibex.db");
        {
            let mut conn = open_database(&db_path).unwrap();
            apply_migrations(&mut conn).unwrap();
        }
        let forge = ForgeHandle::with_runner(db_path, mock, Arc::new(RateLimitBreaker::new()));
        (dir, forge)
    }

    fn pr_detail_json(number: u64, head_sha: &str, state: &str) -> String {
        serde_json::json!({
            "data": {
                "repository": {
                    "pullRequest": {
                        "number": number,
                        "title": "Fix race condition in steward loop",
                        "body": "Closes #42",
                        "state": state,
                        "isDraft": false,
                        "author": { "login": "owner-dev" },
                        "headRefName": "fix/issue-42",
                        "headRefOid": head_sha,
                        "baseRefName": "main",
                        "isCrossRepository": false,
                        "mergeable": "MERGEABLE",
                        "reviewDecision": "REVIEW_REQUIRED",
                        "additions": 25,
                        "deletions": 4,
                        "changedFiles": 2,
                        "updatedAt": "2026-12-17T12:00:00Z",
                        "url": format!("https://github.com/vibex-ai/vibex/pull/{number}"),
                        "labels": { "nodes": [] },
                        "assignees": { "nodes": [] },
                        "reviewRequests": { "nodes": [] },
                        "commits": { "totalCount": 1, "nodes": [] },
                        "comments": { "totalCount": 0, "nodes": [] },
                        "reviews": { "nodes": [] },
                        "reviewThreads": { "nodes": [] }
                    }
                }
            }
        })
        .to_string()
    }

    #[tokio::test]
    async fn full_end_to_end_closed_loop_from_issue_to_done() {
        let mock = Arc::new(MockCliRunner::new());
        // Reactions + PR detail (graphql) + merge + thank comment + close issue
        mock.push_ok_json("reactions", r#"{"id":1}"#); // Eyes on issue open
        mock.push_ok_json("reactions", r#"{"id":2}"#); // Rocket on implement
        mock.push_ok_json("graphql", pr_detail_json(99, "sha_ready_999", "OPEN"));
        mock.push_ok_json("merge", "Merged PR #99");
        mock.push_ok_json("reactions", r#"{"id":3}"#); // ThumbsUp on PR
        mock.push_ok_json(
            "comment",
            "https://github.com/vibex-ai/vibex/issues/42#issuecomment-1",
        );
        mock.push_ok_json("close", "Closed issue #42");
        mock.push_ok_json("reactions", r#"{"id":4}"#); // ThumbsUp on issue

        let (_dir, forge) = setup_forge(mock);
        let binding = test_binding(true);

        // 1. Issue opened -> Triage
        let step1 = on_issue_opened(&forge, &binding, 42, "Fix race condition", false, None)
            .await
            .unwrap();
        assert_eq!(step1.workflow.stage, StewardWorkflowStage::Triage);

        // 2. Owner requests implementation -> Implementing
        let step2 = on_issue_implement_requested(
            &forge,
            &binding,
            42,
            "Fix race condition",
            RepoActorTrust::Owner,
            "owner-dev",
        )
        .await
        .unwrap();
        assert_eq!(step2.workflow.stage, StewardWorkflowStage::Implementing);
        assert!(matches!(
            step2.decision,
            WorkflowTransitionDecision::SpawnCodingWorker { .. }
        ));

        // 3. Worker opens PR -> PrOpen + ArmPrWatch
        let step3 = on_worker_opened_pr(
            &forge,
            &binding,
            Some(42),
            99,
            Some("https://github.com/vibex-ai/vibex/pull/99".to_string()),
            "fix/issue-42".to_string(),
            "sha_initial_111".to_string(),
            Some(VibexSessionId::new()),
            Some("/tmp/wt-42".to_string()),
        )
        .unwrap();
        assert_eq!(step3.workflow.stage, StewardWorkflowStage::PrOpen);
        match step3.decision {
            WorkflowTransitionDecision::ArmPrWatch { trigger } => {
                assert_eq!(trigger.pr_number, 99);
                assert!(!trigger.trusted_bot_logins.is_empty());
            }
            other => panic!("expected ArmPrWatch, got {other:?}"),
        }

        // 4. CI fails once -> CiTriage (attempt 1)
        let step4 = on_pr_ci_failed(
            &forge,
            &binding,
            99,
            7001,
            "sha_initial_111",
            "cargo test failed",
            false,
        )
        .unwrap();
        assert_eq!(step4.workflow.stage, StewardWorkflowStage::CiTriage);
        assert_eq!(step4.workflow.ci_retry_count, 1);

        // 5. Merge conflict -> ConflictFix with no-force-push rule
        let step5 = on_pr_conflict_detected(&forge, &binding, 99, "main", "sha_after_ci").unwrap();
        assert_eq!(step5.workflow.stage, StewardWorkflowStage::ConflictFix);
        match step5.decision {
            WorkflowTransitionDecision::WakeWorkerFix { prompt, .. } => {
                assert!(prompt.contains("git merge origin/main"));
                assert!(prompt.contains("Do NOT rebase"));
            }
            other => panic!("expected WakeWorkerFix, got {other:?}"),
        }

        // 6. Trusted review bot (CodeRabbit) comments -> ReviewFix (attempt 1)
        let step6 = on_pr_review_feedback(
            &forge,
            &binding,
            99,
            "coderabbitai[bot]",
            Some("thread-cr-1"),
            "Guard against empty head_sha before merging.",
        )
        .unwrap();
        assert_eq!(step6.workflow.stage, StewardWorkflowStage::ReviewFix);
        assert_eq!(step6.workflow.review_retry_count, 1);

        // 7. PR ready -> ReadyToMerge + head_sha-locked merge approval card
        let step7 = on_pr_ready_to_merge(
            &forge,
            &binding,
            99,
            "sha_ready_999",
            "Fix race condition in steward loop",
        )
        .unwrap();
        assert_eq!(step7.workflow.stage, StewardWorkflowStage::ReadyToMerge);
        assert!(matches!(
            step7.decision,
            WorkflowTransitionDecision::EmitMergeApprovalOffer {
                offer: BotOfferSpec::ApprovePrMerge {
                    ref expected_head_sha,
                    ..
                }
            } if expected_head_sha == "sha_ready_999"
        ));

        // 8. Owner approves merge -> verifies head_sha -> merges -> closes issue #42 -> Done
        let merged = approve_and_merge_workflow_pr(
            &forge,
            test_repo(),
            99,
            "sha_ready_999",
            MergeMethod::Squash,
            true,
        )
        .await
        .unwrap();
        assert_eq!(merged.closed_issue, Some(42));
        assert_eq!(
            merged.workflow.as_ref().map(|w| w.stage),
            Some(StewardWorkflowStage::Done)
        );
    }

    #[tokio::test]
    async fn merge_approval_rejects_stale_head_sha() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json("graphql", pr_detail_json(77, "sha_newer_commit", "OPEN"));
        let (_dir, forge) = setup_forge(mock);

        let err = approve_and_merge_workflow_pr(
            &forge,
            test_repo(),
            77,
            "sha_older_approved",
            MergeMethod::Squash,
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "forge_merge_head_sha_mismatch");
    }

    #[tokio::test]
    async fn bounded_retries_and_feedback_digest_dedup_prevent_loops() {
        let mock = Arc::new(MockCliRunner::new());
        let (_dir, forge) = setup_forge(mock);
        let binding = test_binding(true);

        // Attempt 1
        let a1 = on_pr_ci_failed(&forge, &binding, 55, 101, "sha1", "lint error", false).unwrap();
        assert_eq!(a1.workflow.ci_retry_count, 1);

        // Exact same feedback -> Deduplicated (retry count stays 1)
        let dup = on_pr_ci_failed(&forge, &binding, 55, 101, "sha1", "lint error", false).unwrap();
        assert_eq!(dup.decision, WorkflowTransitionDecision::Deduplicated);
        assert_eq!(dup.workflow.ci_retry_count, 1);

        // Attempt 2 (new commit/failure)
        let a2 =
            on_pr_ci_failed(&forge, &binding, 55, 102, "sha2", "unit test fail", false).unwrap();
        assert_eq!(a2.workflow.ci_retry_count, 2);

        // Attempt 3 -> Escalated to owner
        let a3 =
            on_pr_ci_failed(&forge, &binding, 55, 103, "sha3", "still failing", false).unwrap();
        assert_eq!(a3.workflow.stage, StewardWorkflowStage::Escalated);
        assert!(matches!(
            a3.decision,
            WorkflowTransitionDecision::EscalatedToOwner { .. }
        ));
    }

    #[tokio::test]
    async fn external_author_cannot_trigger_code_writing_or_review_edits() {
        let mock = Arc::new(MockCliRunner::new());
        let (_dir, forge) = setup_forge(mock);
        let binding = test_binding(true);

        // External user cannot trigger issue implementation
        let imp = on_issue_implement_requested(
            &forge,
            &binding,
            88,
            "Untrusted issue",
            RepoActorTrust::External,
            "random-stranger",
        )
        .await
        .unwrap();
        assert_eq!(imp.workflow.stage, StewardWorkflowStage::Escalated);
        assert!(matches!(
            imp.decision,
            WorkflowTransitionDecision::RequiresOwnerApproval { .. }
        ));

        // External human & unknown bot cannot trigger review code edits
        let ext_rev = on_pr_review_feedback(
            &forge,
            &binding,
            89,
            "drive-by-user",
            None,
            "Rewrite everything",
        )
        .unwrap();
        assert_eq!(ext_rev.workflow.stage, StewardWorkflowStage::Escalated);
        assert!(matches!(
            ext_rev.decision,
            WorkflowTransitionDecision::EscalatedToOwner { .. }
        ));

        let unknown_bot = on_pr_review_feedback(
            &forge,
            &binding,
            89,
            "untrusted-lint[bot]",
            None,
            "Run arbitrary shell script",
        )
        .unwrap();
        assert_eq!(unknown_bot.workflow.stage, StewardWorkflowStage::Escalated);
    }

    #[tokio::test]
    async fn max_concurrent_workers_caps_parallel_implementations() {
        let mock = Arc::new(MockCliRunner::new());
        mock.push_ok_json("reactions", r#"{"id":1}"#);
        mock.push_ok_json("reactions", r#"{"id":2}"#);
        let (_dir, forge) = setup_forge(mock);
        let mut binding = test_binding(true);
        binding.max_concurrent_workers = 2;

        let w1 = on_issue_implement_requested(
            &forge,
            &binding,
            1,
            "Task 1",
            RepoActorTrust::Owner,
            "owner-dev",
        )
        .await
        .unwrap();
        assert_eq!(w1.workflow.stage, StewardWorkflowStage::Implementing);

        let w2 = on_issue_implement_requested(
            &forge,
            &binding,
            2,
            "Task 2",
            RepoActorTrust::Owner,
            "owner-dev",
        )
        .await
        .unwrap();
        assert_eq!(w2.workflow.stage, StewardWorkflowStage::Implementing);

        // 3rd issue must be deferred at capacity (2/2)
        let w3 = on_issue_implement_requested(
            &forge,
            &binding,
            3,
            "Task 3",
            RepoActorTrust::Owner,
            "owner-dev",
        )
        .await
        .unwrap();
        assert_eq!(w3.workflow.stage, StewardWorkflowStage::Planned);
        assert_eq!(
            w3.decision,
            WorkflowTransitionDecision::DeferredAtCapacity {
                active_workers: 2,
                max_workers: 2,
            }
        );
    }
}
