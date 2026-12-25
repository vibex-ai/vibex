//! `vibex_forge_*` built-in Vibex-use MCP tools for Bots and authorized sessions.
//!
//! Enforces the 3-tier repository authorization model (L1 `allowed_project_ids`,
//! L2 `forge_bot_repo_grants`, L3 `forge_repo_steward_bindings`), hard-forbids
//! Bot PR approvals, routes `ask_to_write` mutations through `BotOfferCard`
//! approval cards, and routes `policy_auto_write` mutations through
//! `ForgeHandle`'s idempotent action ledger.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vibex_core::{
    AddForgeReactionInput, AutomationRuleMode, BotOfferCard, CancelCiRunInput,
    ChangeRequestListQuery, CiRunListQuery, CreateChangeRequestInput, CreateReleaseDraftInput,
    DispatchWorkflowInput, DraftChangeRequestInput, EffectiveBotRepoAccess, ForgeEntityKind,
    ForgeLinkSource, ForgeLinkStrength, ForgeReactionEmoji, ForgeReactionTargetKind, ForgeRepoRef,
    IssueListQuery, LinkSessionForgeInput, PostCommentInput, ReplyReviewThreadInput, RerunCiInput,
    ReviewEvent, ReviewStrictness, RunAiPrReviewInput, SetReviewThreadResolvedInput,
    SubmitReviewInput, TriageCiRunInput, UpdateForgeEntityInput, VibexError, VibexResult,
    VibexSessionId, VibexUseActor, VibexUseTool, WorkspaceId,
};
use vibex_forge::{infer_forge_kind, normalize_forge_host};

use super::{
    VibexUseService, internal_encode_error, optional_bool, optional_string, required_string,
};

impl VibexUseService {
    pub(super) fn forge_tools_available_for_actor(
        &self,
        conn: &vibex_db::DbConnection,
        actor: &VibexUseActor,
    ) -> bool {
        let Some(forge) = self.forge.get() else {
            return false;
        };
        if let Ok(Some(bot)) = self.actor_bot(conn, &actor.session_id) {
            return forge
                .list_bot_accessible_repos(&bot.id)
                .map(|repos| !repos.is_empty())
                .unwrap_or(false);
        }
        false
    }

    pub(super) async fn dispatch_forge_tool(
        &self,
        actor: &VibexUseActor,
        tool: VibexUseTool,
        arguments: &Value,
    ) -> VibexResult<Value> {
        match tool {
            VibexUseTool::ForgeGetStatus => self.forge_get_status(actor, arguments).await,
            VibexUseTool::ForgeListPrs => self.forge_list_prs(actor, arguments).await,
            VibexUseTool::ForgeGetPr => self.forge_get_pr(actor, arguments).await,
            VibexUseTool::ForgeGetPrDiff => self.forge_get_pr_diff(actor, arguments).await,
            VibexUseTool::ForgeListIssues => self.forge_list_issues(actor, arguments).await,
            VibexUseTool::ForgeGetIssue => self.forge_get_issue(actor, arguments).await,
            VibexUseTool::ForgeListCiRuns => self.forge_list_ci_runs(actor, arguments).await,
            VibexUseTool::ForgeGetFailedCiLog => {
                self.forge_get_failed_ci_log(actor, arguments).await
            }
            VibexUseTool::ForgeListLabels => self.forge_list_labels(actor, arguments).await,
            VibexUseTool::ForgeStageReviewDraft => self.forge_stage_review_draft(actor, arguments),
            VibexUseTool::ForgeLinkSession => self.forge_link_session(actor, arguments),
            VibexUseTool::ForgeAddReaction => self.forge_add_reaction(actor, arguments).await,
            VibexUseTool::ForgeUpdateLabels => self.forge_update_labels(actor, arguments).await,
            VibexUseTool::ForgePostComment => self.forge_post_comment(actor, arguments).await,
            VibexUseTool::ForgeReplyReviewThread => {
                self.forge_reply_review_thread(actor, arguments).await
            }
            VibexUseTool::ForgeResolveThread => self.forge_resolve_thread(actor, arguments).await,
            VibexUseTool::ForgeSubmitReview => self.forge_submit_review(actor, arguments).await,
            VibexUseTool::ForgeCreatePr => self.forge_create_pr(actor, arguments).await,
            VibexUseTool::ForgeRerunCi => self.forge_rerun_ci(actor, arguments).await,
            VibexUseTool::ForgeRunAiReview => self.forge_run_ai_review(actor, arguments).await,
            VibexUseTool::ForgeDraftPrDescription => {
                self.forge_draft_pr_description(actor, arguments).await
            }
            VibexUseTool::ForgeListWorkflows => self.forge_list_workflows(actor, arguments).await,
            VibexUseTool::ForgeDispatchWorkflow => {
                self.forge_dispatch_workflow(actor, arguments).await
            }
            VibexUseTool::ForgeCancelCiRun => self.forge_cancel_ci_run(actor, arguments).await,
            VibexUseTool::ForgeListCheckAnnotations => {
                self.forge_list_check_annotations(actor, arguments).await
            }
            VibexUseTool::ForgeTriageCiRun => self.forge_triage_ci_run(actor, arguments).await,
            VibexUseTool::ForgeCreateReleaseDraft => {
                self.forge_create_release_draft(actor, arguments).await
            }
            _ => Err(VibexError::validation(
                "forge_tool_unknown",
                format!("unexpected tool '{}' routed to forge handler", tool.name()),
            )),
        }
    }

    fn require_forge(&self) -> VibexResult<crate::ForgeHandle> {
        self.forge
            .get()
            .map(crate::ForgeHandle::for_steward)
            .ok_or_else(|| {
                VibexError::capability(
                    "forge_unavailable",
                    "Forge service is not attached to this runtime",
                )
            })
    }

    fn resolve_forge_access(
        &self,
        actor: &VibexUseActor,
        raw_repo: &str,
        require_write: bool,
    ) -> VibexResult<(
        crate::ForgeHandle,
        ForgeRepoRef,
        EffectiveBotRepoAccess,
        vibex_core::BotRecord,
    )> {
        let forge = self.require_forge()?;
        let (_, bot) = self.require_bot_context(actor)?;
        let repo = parse_forge_repo_arg(raw_repo)?;
        let access = forge.resolve_bot_repo_access(&bot.id, &repo.repo_key())?;

        if !access.access_level.can_read() {
            return Err(VibexError::permission(
                "forge_repo_access_denied",
                format!(
                    "bot '{}' is not authorized to access repository '{}'",
                    bot.name,
                    repo.repo_key()
                ),
            ));
        }
        if require_write && !access.access_level.can_write_with_approval() {
            return Err(VibexError::permission(
                "forge_repo_write_denied",
                format!(
                    "bot '{}' only has read-only access to repository '{}'; grant ask_to_write or policy_auto_write first",
                    bot.name,
                    repo.repo_key()
                ),
            ));
        }
        Ok((forge, repo, access, bot))
    }

    fn stage_write_approval_if_needed(
        &self,
        actor: &VibexUseActor,
        access: &EffectiveBotRepoAccess,
        action_kind: &str,
        summary_title: &str,
        description: &str,
        payload: Value,
    ) -> VibexResult<Option<Value>> {
        if access.access_level.can_auto_write() {
            return Ok(None);
        }
        let (bots, bot) = self.require_bot_context(actor)?;
        let offer_id = format!(
            "forge_write_{}",
            short_sha256(&format!(
                "{}:{}:{}:{}",
                bot.id.as_str(),
                access.repo_key,
                action_kind,
                payload
            ))
        );
        let card = BotOfferCard {
            offer_id: offer_id.clone(),
            kind: "forge_write_approval".to_string(),
            title: summary_title.to_string(),
            description: description.to_string(),
            action_label: "Approve GitHub Action".to_string(),
            payload: json!({
                "actionKind": action_kind,
                "repoKey": access.repo_key,
                "details": payload,
            }),
            accepted: false,
            dismissed: false,
            created_at_ms: 0,
            session_id: None,
        };
        let recorded =
            bots.record_offer_for_session(&bot.id, Some(actor.session_id.clone()), card)?;
        Ok(Some(json!({
            "status": "approval_requested",
            "offerId": recorded.offer_id,
            "repoKey": access.repo_key,
            "action": action_kind,
            "message": "Repository access level is ask_to_write; staged an approval card for owner confirmation instead of mutating remote state.",
        })))
    }

    // -----------------------------------------------------------------------
    // Read tools
    // -----------------------------------------------------------------------

    async fn forge_get_status(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let forge = self.require_forge()?;
        let (_, bot) = self.require_bot_context(actor)?;
        if let Some(raw_repo) = optional_string(arguments, "repo", 256) {
            let repo = parse_forge_repo_arg(&raw_repo)?;
            let access = forge.resolve_bot_repo_access(&bot.id, &repo.repo_key())?;
            let steward = forge.get_repo_steward(&repo.repo_key())?;
            let readiness = if let Some(ws_id) = access.primary_workspace_id.as_ref() {
                forge.probe_readiness(ws_id).await.ok().map(|(r, _, _)| r)
            } else {
                None
            };
            return Ok(json!({
                "repoKey": repo.repo_key(),
                "access": access,
                "steward": steward,
                "readiness": readiness,
            }));
        }
        let repos = forge.list_bot_accessible_repos(&bot.id)?;
        Ok(json!({
            "botId": bot.id,
            "authorizedRepos": repos,
        }))
    }

    async fn forge_list_prs(&self, actor: &VibexUseActor, arguments: &Value) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let query = ChangeRequestListQuery {
            workspace_id: access.primary_workspace_id,
            repo: Some(repo),
            state: optional_string(arguments, "state", 32),
            author: optional_string(arguments, "author", 128),
            review_requested: optional_bool(arguments, "reviewRequested", false),
            search: optional_string(arguments, "search", 256),
            cursor: None,
            limit: optional_u32(arguments, "limit", 20, 1, 50),
        };
        let page = forge.list_change_requests(query).await?;
        serde_json::to_value(page).map_err(internal_encode_error)
    }

    async fn forge_get_pr(&self, actor: &VibexUseActor, arguments: &Value) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let number = required_u64(arguments, "number")?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let detail = forge
            .get_change_request_detail(access.primary_workspace_id.as_ref(), Some(repo), number)
            .await?;
        serde_json::to_value(detail).map_err(internal_encode_error)
    }

    async fn forge_get_pr_diff(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let number = required_u64(arguments, "number")?;
        let head_sha = optional_string(arguments, "headSha", 128);
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let files = forge
            .get_change_request_diff(
                access.primary_workspace_id.as_ref(),
                Some(repo),
                number,
                head_sha,
            )
            .await?;
        serde_json::to_value(files).map_err(internal_encode_error)
    }

    async fn forge_list_issues(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let query = IssueListQuery {
            workspace_id: access.primary_workspace_id,
            repo: Some(repo),
            state: optional_string(arguments, "state", 32),
            author: optional_string(arguments, "author", 128),
            assignee: optional_string(arguments, "assignee", 128),
            label: optional_string(arguments, "label", 128),
            search: optional_string(arguments, "search", 256),
            cursor: None,
            limit: optional_u32(arguments, "limit", 20, 1, 50),
        };
        let page = forge.list_issues(query).await?;
        serde_json::to_value(page).map_err(internal_encode_error)
    }

    async fn forge_get_issue(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let number = required_u64(arguments, "number")?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let detail = forge
            .get_issue_detail(access.primary_workspace_id.as_ref(), Some(repo), number)
            .await?;
        serde_json::to_value(detail).map_err(internal_encode_error)
    }

    async fn forge_list_ci_runs(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let query = CiRunListQuery {
            workspace_id: access.primary_workspace_id,
            repo: Some(repo),
            branch: optional_string(arguments, "branch", 256),
            cursor: None,
            limit: optional_u32(arguments, "limit", 15, 1, 50),
        };
        let page = forge.list_ci_runs(query).await?;
        serde_json::to_value(page).map_err(internal_encode_error)
    }

    async fn forge_get_failed_ci_log(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let run_id = required_u64(arguments, "runId")?;
        let max_bytes = optional_u32(arguments, "maxBytes", 16_384, 256, 65_536) as usize;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let tail = forge
            .get_failed_log_tail(
                access.primary_workspace_id.as_ref(),
                Some(repo),
                run_id,
                max_bytes,
            )
            .await?;
        serde_json::to_value(tail).map_err(internal_encode_error)
    }

    async fn forge_list_labels(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let labels = forge
            .list_repo_labels(access.primary_workspace_id.as_ref(), Some(repo))
            .await?;
        serde_json::to_value(labels).map_err(internal_encode_error)
    }

    // -----------------------------------------------------------------------
    // Local / Draft tools
    // -----------------------------------------------------------------------

    fn forge_stage_review_draft(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let pr_number = required_u64(arguments, "prNumber")?;
        let head_sha = required_string(arguments, "headSha", 128)?;
        let file_path = required_string(arguments, "filePath", 512)?;
        let body = required_string(arguments, "body", 16_384)?;
        let line_number = arguments
            .get("lineNumber")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let side = optional_string(arguments, "side", 16);
        let (forge, repo, _, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let draft = forge.add_review_draft(
            &repo.repo_key(),
            pr_number,
            &head_sha,
            &file_path,
            line_number,
            side.as_deref(),
            &body,
        )?;
        serde_json::to_value(draft).map_err(internal_encode_error)
    }

    fn forge_link_session(&self, actor: &VibexUseActor, arguments: &Value) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let entity_kind = parse_entity_kind(&required_string(arguments, "entityKind", 16)?)?;
        let entity_number = required_u64(arguments, "entityNumber")?;
        let target_session = match optional_string(arguments, "sessionRef", 128) {
            Some(raw) => vibex_core::VibexUseRef::parse(&raw)
                .and_then(|r| VibexSessionId::parse(r.id).ok())
                .or_else(|| VibexSessionId::parse(raw).ok())
                .ok_or_else(|| {
                    VibexError::validation(
                        "forge_invalid_session_ref",
                        "sessionRef must be a valid session ID or vibex://session/<id>",
                    )
                })?,
            None => actor.session_id.clone(),
        };
        let (forge, repo, _, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let link = forge.link_session(LinkSessionForgeInput {
            session_id: target_session,
            repo_key: repo.repo_key(),
            entity_kind,
            entity_number,
            strength: ForgeLinkStrength::Strong,
            source: ForgeLinkSource::Manual,
        })?;
        serde_json::to_value(link).map_err(internal_encode_error)
    }

    // -----------------------------------------------------------------------
    // Controlled Write tools
    // -----------------------------------------------------------------------

    async fn forge_add_reaction(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let raw_target_kind = required_string(arguments, "targetKind", 64)?;
        let target_id = required_u64(arguments, "targetId")?;
        let raw_emoji = required_string(arguments, "emoji", 32)?;
        let target_kind = match raw_target_kind.trim().to_ascii_lowercase().as_str() {
            "issue" | "pr" | "pull_request" => ForgeReactionTargetKind::Issue,
            "issue_comment" | "comment" => ForgeReactionTargetKind::IssueComment,
            "pull_request_review_comment" | "review_comment" => {
                ForgeReactionTargetKind::PullRequestReviewComment
            }
            other => {
                return Err(VibexError::validation(
                    "forge_invalid_reaction_target",
                    format!("unsupported reaction targetKind '{other}'"),
                ));
            }
        };
        let emoji = ForgeReactionEmoji::parse_flexible(&raw_emoji).ok_or_else(|| {
            VibexError::validation(
                "forge_invalid_reaction_emoji",
                format!("unsupported reaction emoji '{raw_emoji}'"),
            )
        })?;

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = AddForgeReactionInput {
            repo: repo.clone(),
            target_kind,
            target_id,
            emoji,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "add_reaction",
            &format!(
                "Add '{}' reaction on {}",
                emoji.github_content(),
                repo.full_name()
            ),
            &format!("Target #{target_id} ({raw_target_kind})"),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "add_reaction",
            &format!(
                "{}:{:?}:{}:{}",
                repo.repo_key(),
                target_kind,
                target_id,
                emoji.github_content()
            ),
        );
        let receipt = forge.add_reaction(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_update_labels(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let entity_kind = parse_entity_kind(&required_string(arguments, "entityKind", 16)?)?;
        let number = required_u64(arguments, "number")?;
        let add_labels = optional_string_vec(arguments, "addLabels");
        let remove_labels = optional_string_vec(arguments, "removeLabels");
        if add_labels.is_empty() && remove_labels.is_empty() {
            return Err(VibexError::validation(
                "forge_labels_empty",
                "at least one of addLabels or removeLabels must be non-empty",
            ));
        }

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = UpdateForgeEntityInput {
            repo: repo.clone(),
            entity_kind,
            number,
            title: None,
            body: None,
            add_labels,
            remove_labels,
            add_assignees: Vec::new(),
            remove_assignees: Vec::new(),
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "update_labels",
            &format!("Update labels on {}#{}", repo.full_name(), number),
            &format!("+{:?} -{:?}", input.add_labels, input.remove_labels),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "update_labels",
            &format!(
                "{}:{:?}:{}:{:?}:{:?}",
                repo.repo_key(),
                entity_kind,
                number,
                input.add_labels,
                input.remove_labels
            ),
        );
        let receipt = forge.update_forge_entity(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_post_comment(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let entity_kind = parse_entity_kind(&required_string(arguments, "entityKind", 16)?)?;
        let number = required_u64(arguments, "number")?;
        let body = required_string(arguments, "body", 32_768)?;

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = PostCommentInput {
            repo: repo.clone(),
            entity_kind,
            entity_number: number,
            body,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "post_comment",
            &format!("Post comment on {}#{}", repo.full_name(), number),
            &preview_text(&input.body, 200),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "post_comment",
            &format!(
                "{}:{:?}:{}:{}",
                repo.repo_key(),
                entity_kind,
                number,
                input.body
            ),
        );
        let receipt = forge.post_comment(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_reply_review_thread(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let pr_number = required_u64(arguments, "prNumber")?;
        let thread_id = required_string(arguments, "threadId", 256)?;
        let body = required_string(arguments, "body", 32_768)?;

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = ReplyReviewThreadInput {
            repo: repo.clone(),
            pr_number,
            thread_id,
            body,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "reply_review_thread",
            &format!(
                "Reply to review thread on {}#{}",
                repo.full_name(),
                pr_number
            ),
            &preview_text(&input.body, 200),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "reply_review_thread",
            &format!(
                "{}:{}:{}:{}",
                repo.repo_key(),
                pr_number,
                input.thread_id,
                input.body
            ),
        );
        let receipt = forge.reply_review_thread(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_resolve_thread(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let pr_number = required_u64(arguments, "prNumber")?;
        let thread_id = required_string(arguments, "threadId", 256)?;
        let resolved = optional_bool(arguments, "resolved", true);

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = SetReviewThreadResolvedInput {
            repo: repo.clone(),
            pr_number,
            thread_id,
            resolved,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "resolve_review_thread",
            &format!(
                "{} review thread on {}#{}",
                if resolved { "Resolve" } else { "Unresolve" },
                repo.full_name(),
                pr_number
            ),
            &format!("Thread ID: {}", input.thread_id),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "resolve_review_thread",
            &format!(
                "{}:{}:{}:{}",
                repo.repo_key(),
                pr_number,
                input.thread_id,
                resolved
            ),
        );
        let receipt = forge.set_review_thread_resolved(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_submit_review(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let pr_number = required_u64(arguments, "prNumber")?;
        let raw_event = required_string(arguments, "event", 32)?;
        let body = required_string(arguments, "body", 32_768)?;
        let commit_sha = optional_string(arguments, "commitSha", 128);

        let event = match raw_event.trim().to_ascii_lowercase().as_str() {
            "comment" => ReviewEvent::Comment,
            "request_changes" | "request-changes" => ReviewEvent::RequestChanges,
            "approve" | "approved" => {
                return Err(VibexError::permission(
                    "forge_auto_approve_forbidden",
                    "Bots are strictly forbidden from approving Pull Requests; submit 'comment' or 'request_changes' instead",
                ));
            }
            other => {
                return Err(VibexError::validation(
                    "forge_invalid_review_event",
                    format!(
                        "unsupported review event '{other}'; expected 'comment' or 'request_changes'"
                    ),
                ));
            }
        };

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let include_local_drafts = optional_bool(arguments, "includeLocalDrafts", false);
        let input = SubmitReviewInput {
            repo: repo.clone(),
            pr_number,
            event,
            body,
            human_confirmed: false,
            include_local_drafts,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "submit_review",
            &format!(
                "Submit {:?} review on {}#{}",
                event,
                repo.full_name(),
                pr_number
            ),
            &preview_text(&input.body, 200),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "submit_review",
            &format!(
                "{}:{}:{:?}:{}:{}",
                repo.repo_key(),
                pr_number,
                event,
                commit_sha.as_deref().unwrap_or(""),
                input.body
            ),
        );
        let receipt = forge.submit_review(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_create_pr(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let title = required_string(arguments, "title", 512)?;
        let body = required_string(arguments, "body", 32_768)?;
        let head_branch = required_string(arguments, "headBranch", 256)?;
        let base_branch = required_string(arguments, "baseBranch", 256)?;
        let draft = optional_bool(arguments, "draft", true);
        let closes_issue = arguments.get("closesIssue").and_then(Value::as_u64);

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let workspace_id = access
            .primary_workspace_id
            .clone()
            .unwrap_or_else(|| bot.home_workspace_id.clone());
        let input = CreateChangeRequestInput {
            workspace_id,
            repo: repo.clone(),
            title,
            body,
            head_ref: head_branch,
            base_ref: base_branch,
            draft,
            reviewers: Vec::new(),
            labels: Vec::new(),
            session_id: Some(actor.session_id.clone()),
            linked_issue_number: closes_issue,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "create_pr",
            &format!(
                "Create {}PR on {}: {}",
                if draft { "draft " } else { "" },
                repo.full_name(),
                input.title
            ),
            &format!("{} -> {}", input.head_ref, input.base_ref),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "create_pr",
            &format!("{}:{}:{}", repo.repo_key(), input.head_ref, input.base_ref),
        );
        let receipt = forge.create_change_request(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_rerun_ci(&self, actor: &VibexUseActor, arguments: &Value) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let run_id = required_u64(arguments, "runId")?;
        let failed_only = optional_bool(arguments, "failedOnly", true);

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = RerunCiInput {
            repo: repo.clone(),
            run_id,
            failed_only,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "rerun_ci",
            &format!("Rerun CI run #{} on {}", run_id, repo.full_name()),
            if failed_only {
                "Failed jobs only"
            } else {
                "All jobs"
            },
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "rerun_ci",
            &format!("{}:{}:{}", repo.repo_key(), run_id, failed_only),
        );
        let receipt = forge.rerun_ci(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_run_ai_review(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let pr_number = required_u64(arguments, "prNumber")?;
        let strictness = optional_string(arguments, "strictness", 32).and_then(|s| {
            match s.trim().to_ascii_lowercase().as_str() {
                "standard" => Some(ReviewStrictness::Standard),
                "deep_multi_expert" | "deep" | "multi_expert" => {
                    Some(ReviewStrictness::DeepMultiExpert)
                }
                _ => None,
            }
        });
        let requested_publish_mode = optional_string(arguments, "publishMode", 32).and_then(|s| {
            match s.trim().to_ascii_lowercase().as_str() {
                "off" => Some(AutomationRuleMode::Off),
                "draft_or_ask" | "draft" => Some(AutomationRuleMode::DraftOrAsk),
                "auto" => Some(AutomationRuleMode::Auto),
                _ => None,
            }
        });
        let force_re_review = optional_bool(arguments, "forceReReview", false);
        let changed_files_filter = optional_string_vec(arguments, "changedFilesFilter");

        let (forge, repo, access, _bot) = self.resolve_forge_access(actor, &raw_repo, false)?;
        // Enforce access level: only `policy_auto_write` may publish `ReviewEvent::Comment`
        // directly to GitHub; read-only / `ask_to_write` bots downgrade `Auto` to `DraftOrAsk`.
        let effective_publish_mode = match requested_publish_mode {
            Some(AutomationRuleMode::Auto) if !access.access_level.can_auto_write() => {
                Some(AutomationRuleMode::DraftOrAsk)
            }
            None if !access.access_level.can_auto_write() => Some(AutomationRuleMode::DraftOrAsk),
            other => other,
        };

        let outcome = forge
            .run_ai_pr_review(RunAiPrReviewInput {
                workspace_id: None,
                repo: Some(repo),
                pr_number,
                strictness,
                publish_mode: effective_publish_mode,
                force_re_review,
                changed_files_filter,
            })
            .await?;
        serde_json::to_value(outcome).map_err(internal_encode_error)
    }

    async fn forge_draft_pr_description(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let forge = self.require_forge()?;
        let _ = self.require_bot_context(actor)?;
        let raw_workspace_id = required_string(arguments, "workspaceId", 128)?;
        let workspace_id = WorkspaceId::parse(&raw_workspace_id)?;
        let base_ref = optional_string(arguments, "baseRef", 128);
        let head_ref = optional_string(arguments, "headRef", 128);
        let linked_issue_number = arguments
            .get("linkedIssueNumber")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0);
        let verified_tests = optional_string_vec(arguments, "verifiedTests");
        let skipped_checks = optional_string_vec(arguments, "skippedChecks");

        let outcome = forge
            .draft_change_request_description(DraftChangeRequestInput {
                workspace_id,
                base_ref,
                head_ref,
                linked_issue_number,
                verified_tests,
                skipped_checks,
            })
            .await?;
        serde_json::to_value(outcome).map_err(internal_encode_error)
    }

    async fn forge_list_workflows(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let workflows = forge
            .list_workflows(access.primary_workspace_id.as_ref(), Some(repo))
            .await?;
        serde_json::to_value(workflows).map_err(internal_encode_error)
    }

    async fn forge_list_check_annotations(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let run_id = required_u64(arguments, "runId")?;
        let (forge, repo, access, _) = self.resolve_forge_access(actor, &raw_repo, false)?;
        let annotations = forge
            .list_check_annotations(access.primary_workspace_id.as_ref(), Some(repo), run_id)
            .await?;
        serde_json::to_value(annotations).map_err(internal_encode_error)
    }

    async fn forge_triage_ci_run(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let run_id = required_u64(arguments, "runId")?;
        let requested_auto_execute = optional_bool(arguments, "autoExecute", false);
        let (forge, repo, access, _) =
            self.resolve_forge_access(actor, &raw_repo, requested_auto_execute)?;
        // Only bots with policy_auto_write may execute automatic flake reruns directly.
        let effective_auto_execute = requested_auto_execute && access.access_level.can_auto_write();
        let outcome = forge
            .triage_ci_run(TriageCiRunInput {
                workspace_id: access.primary_workspace_id,
                repo: Some(repo),
                run_id,
                branch: optional_string(arguments, "branch", 256),
                head_sha: optional_string(arguments, "headSha", 128),
                workflow_name: optional_string(arguments, "workflowName", 256),
                pr_number: arguments
                    .get("prNumber")
                    .and_then(Value::as_u64)
                    .filter(|n| *n > 0),
                event_name: None,
                auto_execute: effective_auto_execute,
            })
            .await?;
        serde_json::to_value(outcome).map_err(internal_encode_error)
    }

    async fn forge_dispatch_workflow(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let workflow_id = required_string(arguments, "workflowId", 256)?;
        let git_ref = required_string(arguments, "gitRef", 256)?;
        let mut inputs = BTreeMap::new();
        if let Some(obj) = arguments.get("inputs").and_then(Value::as_object) {
            for (k, v) in obj {
                if let Some(val_str) = v.as_str() {
                    inputs.insert(k.clone(), val_str.to_string());
                } else {
                    inputs.insert(k.clone(), v.to_string());
                }
            }
        }

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let policy_mode = forge
            .get_repo_steward(&repo.repo_key())
            .ok()
            .flatten()
            .map(|b| b.policy.workflow_dispatch)
            .unwrap_or(AutomationRuleMode::DraftOrAsk);

        if policy_mode == AutomationRuleMode::Off {
            return Err(VibexError::permission(
                "forge_workflow_dispatch_disabled",
                "workflow_dispatch is disabled by repository automation policy",
            ));
        }

        let input = DispatchWorkflowInput {
            repo: repo.clone(),
            workflow_id: workflow_id.clone(),
            git_ref: git_ref.clone(),
            inputs,
            human_confirmed: false,
        };

        // Always require explicit owner approval when policy is DraftOrAsk OR access is ask_to_write.
        if policy_mode == AutomationRuleMode::DraftOrAsk || !access.access_level.can_auto_write() {
            let bots = self.bots.get().ok_or_else(|| {
                VibexError::capability("bot_unavailable", "Bot service is unavailable")
            })?;
            let card = BotOfferCard {
                offer_id: format!(
                    "forge_dispatch_workflow:{}:{}:{}:{}",
                    repo.repo_key(),
                    workflow_id,
                    git_ref,
                    chrono::Utc::now().timestamp_millis()
                ),
                kind: "forge_dispatch_workflow".to_string(),
                title: format!(
                    "Run workflow '{workflow_id}' on {}/{git_ref}",
                    repo.full_name()
                ),
                description: format!(
                    "Workflow dispatch requires owner approval before triggering '{workflow_id}' on '{git_ref}'."
                ),
                action_label: "Run Workflow".to_string(),
                payload: serde_json::to_value(&input).unwrap_or_default(),
                accepted: false,
                dismissed: false,
                created_at_ms: 0,
                session_id: None,
            };
            let recorded = bots.record_offer(&bot.id, card)?;
            return Ok(json!({
                "status": "approval_requested",
                "offerId": recorded.offer_id,
                "repoKey": access.repo_key,
                "action": "dispatch_workflow",
                "message": "Staged a workflow_dispatch approval card for owner confirmation.",
            }));
        }

        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "dispatch_workflow",
            &format!("{}:{}:{}", repo.repo_key(), workflow_id, git_ref),
        );
        let receipt = forge.dispatch_workflow(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_cancel_ci_run(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let run_id = required_u64(arguments, "runId")?;
        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = CancelCiRunInput {
            repo: repo.clone(),
            run_id,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "cancel_ci_run",
            &format!("Cancel CI run #{run_id} on {}", repo.full_name()),
            &format!("Cancel active run #{run_id}"),
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "cancel_ci_run",
            &format!("{}:{run_id}", repo.repo_key()),
        );
        let receipt = forge.cancel_ci_run(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }

    async fn forge_create_release_draft(
        &self,
        actor: &VibexUseActor,
        arguments: &Value,
    ) -> VibexResult<Value> {
        let raw_repo = required_string(arguments, "repo", 256)?;
        let tag_name = required_string(arguments, "tagName", 128)?;
        let title = required_string(arguments, "title", 256)?;
        let notes = required_string(arguments, "notes", 64_000)?;
        let target_commitish = optional_string(arguments, "targetCommitish", 128);
        let prerelease = optional_bool(arguments, "prerelease", false);

        let (forge, repo, access, bot) = self.resolve_forge_access(actor, &raw_repo, true)?;
        let input = CreateReleaseDraftInput {
            repo: repo.clone(),
            tag_name: tag_name.clone(),
            target_commitish,
            title: title.clone(),
            notes,
            prerelease,
            draft: true,
        };
        if let Some(offer_resp) = self.stage_write_approval_if_needed(
            actor,
            &access,
            "create_release_draft",
            &format!("Create release draft '{tag_name}' on {}", repo.full_name()),
            &title,
            serde_json::to_value(&input).unwrap_or_default(),
        )? {
            return Ok(offer_resp);
        }
        let idem = resolve_idempotency_key(
            arguments,
            &bot.id,
            "create_release_draft",
            &format!("{}:{tag_name}", repo.repo_key()),
        );
        let receipt = forge.create_release_draft(&idem, input).await?;
        serde_json::to_value(receipt).map_err(internal_encode_error)
    }
}

fn parse_forge_repo_arg(raw: &str) -> VibexResult<ForgeRepoRef> {
    let trimmed = raw
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches(".git")
        .trim_matches('/');
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    let (host, owner, name) = match parts.as_slice() {
        [owner, name] => (
            "github.com".to_string(),
            (*owner).to_string(),
            (*name).to_string(),
        ),
        [host, owner, name, ..] => (
            normalize_forge_host(host),
            (*owner).to_string(),
            (*name).to_string(),
        ),
        _ => {
            return Err(VibexError::validation(
                "forge_invalid_repo",
                format!(
                    "expected repository as 'owner/repo' or 'github.com/owner/repo', got '{raw}'"
                ),
            ));
        }
    };
    let kind = infer_forge_kind(&host);
    Ok(ForgeRepoRef {
        kind,
        host,
        owner,
        name,
        remote_name: "origin".to_string(),
    })
}

fn parse_entity_kind(raw: &str) -> VibexResult<ForgeEntityKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pr" | "pull_request" | "pull" => Ok(ForgeEntityKind::Pr),
        "issue" => Ok(ForgeEntityKind::Issue),
        other => Err(VibexError::validation(
            "forge_invalid_entity_kind",
            format!("expected entityKind 'issue' or 'pr', got '{other}'"),
        )),
    }
}

fn required_u64(arguments: &Value, key: &str) -> VibexResult<u64> {
    arguments
        .get(key)
        .and_then(Value::as_u64)
        .filter(|v| *v > 0)
        .ok_or_else(|| {
            VibexError::validation(
                "forge_invalid_argument",
                format!("'{key}' must be a positive integer"),
            )
        })
}

fn optional_u32(arguments: &Value, key: &str, default: u32, min: u32, max: u32) -> u32 {
    arguments
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .map(|v| v.clamp(min, max))
        .unwrap_or(default)
}

fn optional_string_vec(arguments: &Value, key: &str) -> Vec<String> {
    arguments
        .get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_idempotency_key(
    arguments: &Value,
    bot_id: &vibex_core::BotId,
    action: &str,
    fingerprint: &str,
) -> String {
    if let Some(explicit) = optional_string(arguments, "idempotencyKey", 160) {
        return explicit;
    }
    format!(
        "bot:{}:{}:{}",
        bot_id.as_str(),
        action,
        short_sha256(fingerprint)
    )
}

fn short_sha256(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(24);
    for b in &digest[..12] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn preview_text(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}...")
}

// ---------------------------------------------------------------------------
// Phase 2: Ephemeral Bot Worker Git Commit & Push Identity
// ---------------------------------------------------------------------------

impl VibexUseService {
    /// Resolves the Bot owning `session_id` — either directly via `bot_sessions`,
    /// via active `Controlled` bot custody (`bot_managed_sessions`), indirectly by
    /// walking parent delegations / `session_ownership_edges` (up to depth 4 for
    /// Bot-delegated coding workers), or via `forge_steward_workflows`.
    /// Returns `Ok(None)` for ordinary human sessions and sessions paused by a
    /// human takeover (`PausedByHuman`).
    fn resolve_session_owning_bot(
        &self,
        conn: &vibex_db::DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<vibex_core::BotRecord>> {
        if let Some(bot) = self.actor_bot(conn, session_id)? {
            return Ok(Some(bot));
        }

        if let Some(managed) =
            vibex_db::BotManagedSessionRepository::active_for_session(conn, session_id)?
        {
            return match managed.state {
                vibex_core::BotManagedSessionState::Controlled => {
                    vibex_db::BotRepository::get(conn, &managed.bot_id)
                }
                vibex_core::BotManagedSessionState::PausedByHuman
                | vibex_core::BotManagedSessionState::Released => Ok(None),
            };
        }

        let mut visited = std::collections::HashSet::new();
        let mut frontier = std::collections::VecDeque::new();
        visited.insert(session_id.clone());
        frontier.push_back((session_id.clone(), 0_u8));

        while let Some((current, depth)) = frontier.pop_front() {
            if depth >= 4 {
                continue;
            }
            let mut parents = Vec::new();
            for delegation in vibex_db::list_delegations_for_child(conn, &current)? {
                parents.push(delegation.parent_session_id);
            }
            if let Some(parent_id) =
                vibex_db::SessionOwnershipRepository::parent_of(conn, &current)?
            {
                parents.push(parent_id);
            }
            for parent_id in parents {
                if !visited.insert(parent_id.clone()) {
                    continue;
                }
                if let Some(bot) = self.actor_bot(conn, &parent_id)? {
                    return Ok(Some(bot));
                }
                frontier.push_back((parent_id, depth + 1));
            }
        }

        // Fallback: check active Repo Steward workflows directly linked to this worker.
        if let Ok(workflows) =
            vibex_db::ForgeStewardRepository::list_workflows(conn, None, false, 64)
            && let Some(wf) = workflows
                .into_iter()
                .find(|w| w.worker_session_id.as_ref() == Some(session_id))
            && let Some(bot) = vibex_db::BotRepository::get(conn, &wf.bot_id)?
        {
            return Ok(Some(bot));
        }

        Ok(None)
    }

    fn resolve_authorized_steward_git_binding(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<(vibex_core::RepoStewardBinding, std::path::PathBuf)>> {
        let Some(forge) = self.forge.get() else {
            return Ok(None);
        };
        let conn = self.open()?;
        let Some(owning_bot) = self.resolve_session_owning_bot(&conn, session_id)? else {
            return Ok(None);
        };
        let Some(session) = vibex_db::SessionRepository::get(&conn, session_id)? else {
            return Ok(None);
        };
        drop(conn);

        let Some(binding) = forge.steward_binding_for_workspace(&session.workspace_id)? else {
            return Ok(None);
        };
        if binding.repo.kind != vibex_core::ForgeKind::GitHub
            || !binding.auth_identity.is_github_app()
        {
            return Ok(None);
        }

        let authorized = owning_bot.id == binding.bot_id
            || forge
                .resolve_bot_repo_access(&owning_bot.id, &binding.repo_key)
                .map(|access| access.access_level.can_write_with_approval())
                .unwrap_or(false);
        if !authorized {
            return Ok(None);
        }

        Ok(Some((
            binding,
            std::path::PathBuf::from(session.workspace_root),
        )))
    }

    pub(super) fn session_git_identity_env(
        &self,
        session_id: &VibexSessionId,
        credential_helper_executable: Option<&std::path::Path>,
    ) -> Vec<(String, String)> {
        let Some(exe) = credential_helper_executable else {
            return Vec::new();
        };
        let Some(credential_helper_cmd) = vibex_forge::format_git_credential_helper_command(exe)
        else {
            return Vec::new();
        };
        let Ok(Some((binding, workspace_root))) =
            self.resolve_authorized_steward_git_binding(session_id)
        else {
            return Vec::new();
        };
        let vibex_core::StewardAuthIdentity::GitHubApp {
            bot_login,
            bot_user_id,
            ..
        } = binding.auth_identity
        else {
            return Vec::new();
        };

        let mut extra_rewrite_urls = Vec::new();
        if let Some(raw_remote_url) = vibex_forge::read_git_remote_url_from_workspace(
            &workspace_root,
            &binding.repo.remote_name,
        ) {
            extra_rewrite_urls.push(raw_remote_url);
        }

        vibex_forge::build_steward_git_identity_env(&vibex_forge::StewardGitEnvSpec {
            repo: binding.repo,
            bot_login,
            bot_user_id,
            extra_rewrite_urls,
            credential_helper_cmd,
        })
    }

    pub(super) async fn resolve_session_git_credential(
        &self,
        actor: &VibexUseActor,
        requested_host: &str,
        requested_path: Option<&str>,
    ) -> VibexResult<Value> {
        let forge = self.require_forge()?;
        let Some((binding, _)) = self.resolve_authorized_steward_git_binding(&actor.session_id)?
        else {
            return Err(VibexError::permission(
                "forge_git_credential_denied",
                "caller session is not authorized for GitHub App git credentials",
            ));
        };

        let Some(raw_path) = requested_path.map(str::trim).filter(|s| !s.is_empty()) else {
            return Err(VibexError::permission(
                "forge_git_credential_path_required",
                "repository path is required to scope GitHub App git credentials",
            ));
        };
        let Some((req_owner, req_repo)) = vibex_forge::parse_github_credential_repo_path(raw_path)
        else {
            return Err(VibexError::permission(
                "forge_git_credential_path_invalid",
                "repository path is invalid",
            ));
        };
        let normalized_host = normalize_forge_host(requested_host);
        if !normalized_host.eq_ignore_ascii_case(&binding.repo.host)
            || !req_owner.eq_ignore_ascii_case(&binding.repo.owner)
            || !req_repo.eq_ignore_ascii_case(&binding.repo.name)
        {
            return Err(VibexError::permission(
                "forge_git_credential_repo_mismatch",
                format!(
                    "credential request for '{normalized_host}/{req_owner}/{req_repo}' does not match authorized steward repository '{}'",
                    binding.repo.repo_key()
                ),
            ));
        }

        let (_bot_login, token) = forge
            .mint_steward_github_app_token_for_repo(&binding.repo)
            .await?;
        Ok(json!({
            "username": "x-access-token",
            "password": token,
        }))
    }
}
