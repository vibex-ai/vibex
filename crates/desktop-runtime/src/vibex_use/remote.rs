//! Cross-instance routing for Vibex-use tools (`vibex://@<instance_id>/...`).
//!
//! All remote dispatch is strictly scoped to Bot callers that hold an explicit
//! [`vibex_core::BotRemoteGrant`] on the target `(instance_id, workspace/project)`
//! and satisfy [`VibexUseService::enforce_bot_code_mutation_authority`].

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use vibex_core::{
    AgentAuthContextId, AgentId, AgentSessionSafety, ApprovalCardView, BotId,
    BotRemoteApprovalStatus, BotRemoteDelegationRecord, BotRemoteDelegationStatus, BotRemoteGrant,
    CreateAgentSessionRequest, DelegationBlockedOn, DelegationCompletionPolicy,
    DelegationOwnershipKind, DelegationTaskPhase, DelegationTaskView, ErrorCategory,
    FetchTimelineRequest, MessageProvenance, PeerWorkspaceSummary, PermissionResponseKind,
    SendAgentMessageRequest, SessionRuntimeSelection, SessionToolSettings,
    SteerAgentMessageRequest, SteerMessageOutcome, TimelineItem, TimelinePayload,
    UserMessageDelivery, VIBEX_USE_APPROVAL_READ_CHARS, VIBEX_USE_DEFAULT_READ_ITEMS,
    VIBEX_USE_IDEMPOTENCY_KEY_CHARS, VIBEX_USE_MAX_READ_ITEMS, VIBEX_USE_TITLE_CHARS, VibexError,
    VibexResult, VibexSessionId, VibexUseActor, VibexUseOperationState, VibexUseRef,
    VibexUseRemoteInstanceSummary, VibexUseResourceKind, VibexUseRuntimeOption,
    VibexUseSendDelivery, VibexUseTool, VibexUseWorkspaceOption, WorkspaceId, WorkspaceMode,
    bounded_chars, fence_untrusted_approval, normalize_peer_instance_id,
};
use vibex_db::{
    BotRemoteApprovalRepository, BotRemoteDelegationRepository, BotRemoteGrantRepository,
    BotRepository, BotSessionRepository, CreateBotRemoteDelegationInput, DbConnection,
    VibexUseOperationRepository,
};

use super::{
    VibexUseService, arguments_fingerprint, bounded_usize, is_steer_fallback_eligible,
    map_steer_error, optional_bool, optional_string, required_string, runtime_option,
    runtime_option_unavailable, selection_fingerprint, use_codes,
};
use crate::PeerRuntimeClient;

const REMOTE_DISCOVER_PEER_TIMEOUT: Duration = Duration::from_secs(2);

fn parse_optional_instance_id(raw: &str) -> VibexResult<Option<String>> {
    normalize_peer_instance_id(raw)
        .map_err(|msg| VibexError::validation(use_codes::REQUEST_INVALID, msg))
}

pub(super) fn extract_remote_instance_from_ref(
    arguments: &serde_json::Value,
    field: &str,
    expected_kind: VibexUseResourceKind,
) -> VibexResult<Option<(String, VibexUseRef)>> {
    let Some(raw) = optional_string(arguments, field, 512) else {
        return Ok(None);
    };
    let Some(reference) = VibexUseRef::parse(&raw) else {
        return Ok(None);
    };
    if reference.kind != expected_kind {
        return Ok(None);
    }
    Ok(reference
        .instance_id
        .clone()
        .map(|instance_id| (instance_id, reference)))
}

pub(super) fn extract_remote_instance_for_create_session(
    arguments: &serde_json::Value,
) -> VibexResult<Option<String>> {
    if let Some(raw) = optional_string(arguments, "instanceId", 128)
        && let Some(id) = parse_optional_instance_id(&raw)?
    {
        return Ok(Some(id));
    }
    if let Some((instance_id, _)) = extract_remote_instance_from_ref(
        arguments,
        "workspaceRef",
        VibexUseResourceKind::Workspace,
    )? {
        return Ok(Some(instance_id));
    }
    if let Some((instance_id, _)) = extract_remote_instance_from_ref(
        arguments,
        "selectionRef",
        VibexUseResourceKind::RuntimeOption,
    )? {
        return Ok(Some(instance_id));
    }
    Ok(None)
}

pub(super) fn extract_remote_instance_for_delegate(
    arguments: &serde_json::Value,
) -> VibexResult<Option<String>> {
    if let Some(raw) = optional_string(arguments, "instanceId", 128)
        && let Some(id) = parse_optional_instance_id(&raw)?
    {
        return Ok(Some(id));
    }
    if let Some(session_obj) = arguments.get("session") {
        if let Some(raw) = optional_string(session_obj, "instanceId", 128)
            && let Some(id) = parse_optional_instance_id(&raw)?
        {
            return Ok(Some(id));
        }
        if let Some((instance_id, _)) = extract_remote_instance_from_ref(
            session_obj,
            "workspaceRef",
            VibexUseResourceKind::Workspace,
        )? {
            return Ok(Some(instance_id));
        }
        if let Some((instance_id, _)) = extract_remote_instance_from_ref(
            session_obj,
            "sessionRef",
            VibexUseResourceKind::Session,
        )? {
            return Ok(Some(instance_id));
        }
    }
    if let Some((instance_id, _)) = extract_remote_instance_from_ref(
        arguments,
        "selectionRef",
        VibexUseResourceKind::RuntimeOption,
    )? {
        return Ok(Some(instance_id));
    }
    Ok(None)
}

pub(super) fn remote_delegation_phase(status: BotRemoteDelegationStatus) -> DelegationTaskPhase {
    match status {
        BotRemoteDelegationStatus::Dispatching => DelegationTaskPhase::Queued,
        BotRemoteDelegationStatus::Running
        | BotRemoteDelegationStatus::BlockedApproval
        | BotRemoteDelegationStatus::Disconnected => DelegationTaskPhase::Active,
        BotRemoteDelegationStatus::Completed => DelegationTaskPhase::Completed,
        BotRemoteDelegationStatus::Failed => DelegationTaskPhase::Failed,
        BotRemoteDelegationStatus::Canceled => DelegationTaskPhase::Cancelled,
    }
}

pub(super) fn remote_delegation_to_task_view(
    record: &BotRemoteDelegationRecord,
    pending_approval_id: Option<String>,
) -> DelegationTaskView {
    let phase = remote_delegation_phase(record.status);
    let task_ref =
        VibexUseRef::new_remote(&record.instance_id, VibexUseResourceKind::Task, &record.id);
    let session_ref = record
        .remote_session_id
        .as_ref()
        .map(|sid| VibexUseRef::remote_session(&record.instance_id, sid));
    let blocked_on = if record.status == BotRemoteDelegationStatus::BlockedApproval {
        pending_approval_id.map(|request_id| DelegationBlockedOn::Permission { request_id })
    } else {
        None
    };
    let task_summary = record
        .summary
        .clone()
        .or_else(|| {
            if record.status == BotRemoteDelegationStatus::Disconnected {
                Some(format!(
                    "Remote instance '{}' is temporarily disconnected; awaiting reconnect.",
                    record.instance_id
                ))
            } else {
                None
            }
        })
        .unwrap_or_default();
    DelegationTaskView {
        task_ref,
        session_ref,
        parent_session_ref: VibexUseRef::session(&record.parent_session_id),
        root_session_ref: VibexUseRef::session(&record.parent_session_id),
        title: record
            .title
            .clone()
            .unwrap_or_else(|| "Remote delegated task".to_string()),
        task_summary,
        phase,
        legacy_status: record.status.as_str().to_string(),
        ownership_kind: DelegationOwnershipKind::OwnedChild,
        completion_policy: DelegationCompletionPolicy::OwnerReview,
        parent_task_ref: None,
        follows_task_ref: None,
        blocked_on,
        current_execution_ref: None,
        result_refs: Vec::new(),
        acceptance_criteria: Vec::new(),
        requested_runtime: None,
        effective_runtime: None,
        error_code: record.last_error.clone(),
        revision: 1,
        created_at_ms: record.created_at_ms,
        updated_at_ms: record.updated_at_ms,
        completed_at_ms: record.status.is_terminal().then_some(record.updated_at_ms),
        cancellation_requested_at_ms: (record.status == BotRemoteDelegationStatus::Canceled)
            .then_some(record.updated_at_ms),
    }
}

impl VibexUseService {
    fn caller_bot_id(conn: &DbConnection, actor: &VibexUseActor) -> VibexResult<Option<BotId>> {
        Ok(BotSessionRepository::get_by_session(conn, &actor.session_id)?.map(|link| link.bot_id))
    }

    fn require_caller_bot(&self, conn: &DbConnection, actor: &VibexUseActor) -> VibexResult<BotId> {
        Self::caller_bot_id(conn, actor)?.ok_or_else(|| {
            VibexError::permission(
                "bot_remote_caller_required",
                "cross-instance worker orchestration is only available to authorized Bots",
            )
        })
    }

    fn require_peer_client(&self, instance_id: &str) -> VibexResult<Arc<dyn PeerRuntimeClient>> {
        let pool = self.peer_pool.get().ok_or_else(|| {
            VibexError::capability(
                "peer_pool_unavailable",
                "remote peer pool is not attached to this runtime",
            )
        })?;
        let client = pool.get_peer(instance_id).ok_or_else(|| {
            VibexError::process(
                "peer_instance_offline",
                format!("remote instance '{instance_id}' is offline or not connected"),
            )
        })?;
        if !client.is_online() {
            return Err(VibexError::process(
                "peer_instance_offline",
                format!("remote instance '{instance_id}' is currently offline"),
            ));
        }
        Ok(client)
    }

    fn enforce_remote_workspace_grant(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        instance_id: &str,
        workspace: &PeerWorkspaceSummary,
        require_mutation: bool,
        action_label: &str,
    ) -> VibexResult<(BotId, BotRemoteGrant)> {
        let bot_id = self.require_caller_bot(conn, actor)?;
        if require_mutation {
            self.enforce_bot_code_mutation_authority(conn, actor, action_label)?;
        }
        let grant = BotRemoteGrantRepository::matching_workspace_project_grant(
            conn,
            &bot_id,
            instance_id,
            Some(workspace.project_id.as_str()),
        )?
        .ok_or_else(|| {
            let bot_name = BotRepository::get(conn, &bot_id)
                .ok()
                .flatten()
                .map(|b| b.name)
                .unwrap_or_else(|| bot_id.as_str().to_string());
            VibexError::permission(
                "bot_remote_grant_denied",
                format!(
                    "Bot '{bot_name}' does not have a remote grant for instance '{instance_id}' project '{}'. Ask the owner to enable this remote instance/project in Bot settings.",
                    workspace.project_name
                ),
            )
        })?;
        if require_mutation && !grant.allow_code_mutation {
            return Err(VibexError::permission(
                "bot_remote_mutation_denied",
                format!(
                    "remote grant on instance '{instance_id}' does not permit code mutation for {action_label}"
                ),
            ));
        }
        Ok((bot_id, grant))
    }

    fn enforce_remote_session_access(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        instance_id: &str,
        remote_session_id: &VibexSessionId,
        require_mutation: bool,
        action_label: &str,
    ) -> VibexResult<(BotId, Option<BotRemoteDelegationRecord>)> {
        let bot_id = self.require_caller_bot(conn, actor)?;
        if require_mutation {
            self.enforce_bot_code_mutation_authority(conn, actor, action_label)?;
        }
        if let Some(delegation) = BotRemoteDelegationRepository::get_by_remote_session(
            conn,
            instance_id,
            remote_session_id,
        )? && delegation.bot_id == bot_id
        {
            return Ok((bot_id, Some(delegation)));
        }
        let grants = BotRemoteGrantRepository::list_for_bot(conn, &bot_id)?;
        let matching = grants
            .into_iter()
            .find(|g| g.instance_id == instance_id && (!require_mutation || g.allow_code_mutation));
        if matching.is_none() {
            return Err(VibexError::permission(
                "bot_remote_session_denied",
                format!(
                    "Bot is not authorized to {action_label} session '{}' on instance '{instance_id}'",
                    remote_session_id.as_str()
                ),
            ));
        }
        Ok((bot_id, None))
    }

    async fn resolve_remote_runtime_selection(
        client: &dyn PeerRuntimeClient,
        arguments: &serde_json::Value,
    ) -> VibexResult<SessionRuntimeSelection> {
        let selection_ref = optional_string(arguments, "selectionRef", 512)
            .and_then(|raw| VibexUseRef::parse(&raw));
        let agent_override = optional_string(arguments, "agentId", 128)
            .map(AgentId::parse)
            .transpose()?;

        if let Ok(catalog) =
            tokio::time::timeout(REMOTE_DISCOVER_PEER_TIMEOUT, client.list_runtime_options())
                .await
                .unwrap_or_else(|_| {
                    Err(VibexError::process(
                        "peer_runtime_catalog_timeout",
                        "timed out loading remote runtime options",
                    ))
                })
        {
            if let Some(sel_ref) = selection_ref.as_ref()
                && let Some(opt) = catalog
                    .options
                    .iter()
                    .find(|o| selection_fingerprint(&o.selection) == sel_ref.id)
            {
                return Ok(opt.selection.clone());
            }
            if let Some(agent_id) = agent_override.as_ref()
                && let Some(opt) = catalog.options.iter().find(|o| {
                    &o.selection.agent_id == agent_id && runtime_option_unavailable(o).is_none()
                })
            {
                return Ok(opt.selection.clone());
            }
            if let Some(opt) = catalog
                .options
                .iter()
                .find(|o| runtime_option_unavailable(o).is_none())
            {
                return Ok(opt.selection.clone());
            }
            if let Some(opt) = catalog.options.first() {
                return Ok(opt.selection.clone());
            }
        }

        let fallback_agent = agent_override
            .unwrap_or_else(|| AgentId::parse("claude").expect("builtin claude agent id is valid"));
        Ok(SessionRuntimeSelection::agent_default(
            fallback_agent,
            AgentAuthContextId::new(),
        ))
    }

    async fn resolve_remote_workspace(
        &self,
        bot_id: &BotId,
        client: &dyn PeerRuntimeClient,
        instance_id: &str,
        workspace_ref_raw: Option<&str>,
    ) -> VibexResult<PeerWorkspaceSummary> {
        let workspaces = client.list_workspaces().await?;
        if let Some(raw) = workspace_ref_raw {
            let parsed = VibexUseRef::parse(raw).ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "workspaceRef is invalid")
            })?;
            if parsed.kind != VibexUseResourceKind::Workspace {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "workspaceRef is not a workspace reference",
                ));
            }
            let ws_id = WorkspaceId::parse(&parsed.id).map_err(|_| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "workspaceRef contains an invalid workspace id",
                )
            })?;
            return workspaces
                .into_iter()
                .find(|w| w.workspace_id == ws_id)
                .ok_or_else(|| {
                    VibexError::new(
                        ErrorCategory::Permission,
                        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                        format!(
                            "workspace '{}' was not found on remote instance '{instance_id}'",
                            ws_id.as_str()
                        ),
                    )
                });
        }

        // No workspaceRef passed: pick the first granted workspace on this peer.
        let conn = self.open()?;
        for ws in workspaces {
            if BotRemoteGrantRepository::matching_workspace_project_grant(
                &conn,
                bot_id,
                instance_id,
                Some(ws.project_id.as_str()),
            )?
            .is_some()
            {
                return Ok(ws);
            }
        }
        Err(VibexError::permission(
            "bot_remote_grant_denied",
            format!("no granted workspace was found on remote instance '{instance_id}'"),
        ))
    }

    /// Populates `DiscoverResponse.remote_instances` for Bot callers that hold
    /// at least one [`BotRemoteGrant`].
    pub(super) async fn remote_discover_instances(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<Vec<VibexUseRemoteInstanceSummary>> {
        if !optional_bool(arguments, "includeRemote", true) {
            return Ok(Vec::new());
        }
        let Some(pool) = self.peer_pool.get() else {
            return Ok(Vec::new());
        };
        let instance_filter = optional_string(arguments, "instanceId", 128)
            .map(|raw| parse_optional_instance_id(&raw))
            .transpose()?
            .flatten();
        let include_unavailable = optional_bool(arguments, "includeUnavailable", false);
        let agent_filter = optional_string(arguments, "agentId", 256)
            .map(AgentId::parse)
            .transpose()?;

        let (bot_id, granted_instance_ids) = {
            let conn = self.open()?;
            let Some(bot_id) = Self::caller_bot_id(&conn, actor)? else {
                return Ok(Vec::new());
            };
            let grants = BotRemoteGrantRepository::list_for_bot(&conn, &bot_id)?;
            if grants.is_empty() {
                return Ok(Vec::new());
            }
            let mut ids: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            for grant in grants {
                if let Some(ref filter) = instance_filter
                    && &grant.instance_id != filter
                {
                    continue;
                }
                if seen.insert(grant.instance_id.clone()) {
                    ids.push(grant.instance_id);
                }
            }
            (bot_id, ids)
        };

        let mut results = Vec::new();
        for instance_id in granted_instance_ids {
            let display_name = pool.peer_display_name(&instance_id);
            let Some(client) = pool.get_peer(&instance_id) else {
                results.push(VibexUseRemoteInstanceSummary {
                    instance_id,
                    display_name,
                    online: false,
                    workspaces: Vec::new(),
                    runtime_options: Vec::new(),
                    peer_bots: Vec::new(),
                });
                continue;
            };
            if !client.is_online() {
                results.push(VibexUseRemoteInstanceSummary {
                    instance_id,
                    display_name,
                    online: false,
                    workspaces: Vec::new(),
                    runtime_options: Vec::new(),
                    peer_bots: Vec::new(),
                });
                continue;
            }

            let workspaces_res =
                tokio::time::timeout(REMOTE_DISCOVER_PEER_TIMEOUT, client.list_workspaces()).await;
            let catalog_res =
                tokio::time::timeout(REMOTE_DISCOVER_PEER_TIMEOUT, client.list_runtime_options())
                    .await;

            let (online, raw_workspaces) = match workspaces_res {
                Ok(Ok(ws)) => (true, ws),
                _ => (false, Vec::new()),
            };

            let mut visible_workspaces = Vec::new();
            let mut has_any_peer_bot_grant = false;
            if online && let Ok(conn) = self.open() {
                for ws in raw_workspaces {
                    if BotRemoteGrantRepository::matching_workspace_project_grant(
                        &conn,
                        &bot_id,
                        &instance_id,
                        Some(ws.project_id.as_str()),
                    )
                    .ok()
                    .flatten()
                    .is_some()
                    {
                        visible_workspaces.push(VibexUseWorkspaceOption {
                            reference: VibexUseRef::remote_workspace(
                                &instance_id,
                                ws.workspace_id.as_str(),
                            ),
                            project_id: ws.project_id.as_str().to_string(),
                            label: format!("@{} · {}", instance_id, ws.project_name),
                            workspace_mode: "current_checkout".to_string(),
                            shareable_with_caller: false,
                        });
                    }
                }
                if let Ok(grants) = BotRemoteGrantRepository::list_for_bot(&conn, &bot_id) {
                    has_any_peer_bot_grant = grants.iter().any(|g| {
                        g.instance_id == instance_id
                            && g.grant_kind == vibex_core::BotRemoteGrantKind::PeerBot
                    });
                }
            }

            let mut visible_peer_bots = Vec::new();
            if online && has_any_peer_bot_grant {
                let bots_res = tokio::time::timeout(
                    REMOTE_DISCOVER_PEER_TIMEOUT,
                    client
                        .execute_bot_action(vibex_core::RemoteBotAction::ListDiscoverablePeerBots),
                )
                .await;
                if let Ok(Ok(raw_value)) = bots_res
                    && let Ok(all_bots) = serde_json::from_value::<
                        Vec<vibex_core::DiscoverablePeerBotSummary>,
                    >(raw_value)
                    && let Ok(conn) = self.open()
                {
                    for peer_bot in all_bots {
                        if BotRemoteGrantRepository::matching_peer_bot_grant(
                            &conn,
                            &bot_id,
                            &instance_id,
                            Some(peer_bot.bot_id.as_str()),
                        )
                        .ok()
                        .flatten()
                        .is_some()
                        {
                            visible_peer_bots.push(peer_bot);
                        }
                    }
                }
            }

            let mut remote_options: Vec<VibexUseRuntimeOption> = Vec::new();
            if online && let Ok(Ok(catalog)) = catalog_res {
                for opt in &catalog.options {
                    if agent_filter
                        .as_ref()
                        .is_some_and(|filter| &opt.selection.agent_id != filter)
                    {
                        continue;
                    }
                    let unavailable = runtime_option_unavailable(opt);
                    if unavailable.is_some() && !include_unavailable {
                        continue;
                    }
                    let mut mapped = runtime_option(opt, unavailable);
                    let fp = selection_fingerprint(&opt.selection);
                    mapped.reference = VibexUseRef::remote_runtime_option(&instance_id, &fp);
                    remote_options.push(mapped);
                }
            }

            results.push(VibexUseRemoteInstanceSummary {
                instance_id,
                display_name,
                online,
                workspaces: visible_workspaces,
                runtime_options: remote_options,
                peer_bots: visible_peer_bots,
            });
        }
        Ok(results)
    }

    pub(super) async fn remote_create_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
        instance_id: String,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let workspace_ref = optional_string(arguments, "workspaceRef", 512);
        let title = optional_string(arguments, "title", VIBEX_USE_TITLE_CHARS);
        let first_message = optional_string(arguments, "firstMessage", 64 * 1024);

        let bot_id = {
            let conn = self.open()?;
            self.require_caller_bot(&conn, actor)?
        };
        let client = self.require_peer_client(&instance_id)?;
        let workspace = self
            .resolve_remote_workspace(
                &bot_id,
                client.as_ref(),
                &instance_id,
                workspace_ref.as_deref(),
            )
            .await?;
        {
            let conn = self.open()?;
            self.enforce_remote_workspace_grant(
                &conn,
                actor,
                &instance_id,
                &workspace,
                true,
                "create a remote session",
            )?;
        }

        let runtime = Self::resolve_remote_runtime_selection(client.as_ref(), arguments).await?;
        let session = client
            .create_session(CreateAgentSessionRequest {
                runtime: runtime.clone(),
                workspace_root: workspace.root_path.clone(),
                workspace_mode: WorkspaceMode::CurrentCheckout,
                title,
                safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                session_id: None,
                defer_runtime_materialization: false,
                tools: SessionToolSettings::default(),
                side_chat_parent_session_id: None,
            })
            .await?;

        if let Some(message) = first_message
            && !message.trim().is_empty()
        {
            let _ = client
                .send_message(
                    SendAgentMessageRequest {
                        session_id: session.id.clone(),
                        message_idempotency_key: format!("remote_first:{caller_key}"),
                        desired_runtime: runtime,
                        text: message,
                        attachments: Vec::new(),
                        mentions: Vec::new(),
                        reasoning_effort: None,
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context: None,
                        provenance: MessageProvenance::human_input(),
                    },
                    Some(format!("remote_first:{caller_key}")),
                )
                .await?;
        }

        Ok(serde_json::json!({
            "instanceId": instance_id,
            "sessionRef": VibexUseRef::remote_session(&instance_id, &session.id).as_uri(),
            "workspaceRef": VibexUseRef::remote_workspace(&instance_id, session.workspace_id.as_str()).as_uri(),
            "title": session.title,
            "state": session.state,
            "agentId": session.agent_id,
        }))
    }

    pub(super) async fn remote_delegate(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
        instance_id: String,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let scoped_idempotency_key = format!("{}:{caller_key}", actor.session_id.as_str());
        let task_object = arguments.get("task").cloned().unwrap_or_default();
        let prompt = required_string(&task_object, "prompt", 64 * 1024)?;
        let title = optional_string(&task_object, "title", VIBEX_USE_TITLE_CHARS)
            .unwrap_or_else(|| "Remote delegated task".to_string());
        let session_obj = arguments.get("session").cloned().unwrap_or_default();
        let workspace_ref = optional_string(&session_obj, "workspaceRef", 512)
            .or_else(|| optional_string(arguments, "workspaceRef", 512));
        let reuse_session_ref = optional_string(&session_obj, "sessionRef", 512);

        // 1. Strict idempotency replay: if this parent already reserved a remote
        //    delegation under `caller_key`, return it without creating a duplicate.
        {
            let conn = self.open()?;
            if let Some(existing) = BotRemoteDelegationRepository::get_by_idempotency_key(
                &conn,
                &scoped_idempotency_key,
            )? {
                let task_view = remote_delegation_to_task_view(&existing, None);
                return Ok(serde_json::json!({
                    "instanceId": existing.instance_id,
                    "taskRef": task_view.task_ref.as_uri(),
                    "sessionRef": task_view.session_ref.as_ref().map(VibexUseRef::as_uri),
                    "status": existing.status.as_str(),
                    "title": existing.title,
                    "replayed": true,
                }));
            }
        }

        let bot_id = {
            let conn = self.open()?;
            self.require_caller_bot(&conn, actor)?
        };
        let client = self.require_peer_client(&instance_id)?;
        let workspace = self
            .resolve_remote_workspace(
                &bot_id,
                client.as_ref(),
                &instance_id,
                workspace_ref.as_deref(),
            )
            .await?;
        {
            let conn = self.open()?;
            self.enforce_remote_workspace_grant(
                &conn,
                actor,
                &instance_id,
                &workspace,
                true,
                "delegate a remote worker",
            )?;
        }

        let instance_label = self
            .peer_pool
            .get()
            .map(|pool| pool.peer_display_name(&instance_id));
        let delegation_id = format!("rdel_{}", vibex_core::RequestId::new().as_str());
        let (delegation, created) = {
            let conn = self.open()?;
            BotRemoteDelegationRepository::reserve(
                &conn,
                &CreateBotRemoteDelegationInput {
                    id: &delegation_id,
                    bot_id: &bot_id,
                    parent_session_id: &actor.session_id,
                    item_id: None,
                    instance_id: &instance_id,
                    instance_label: instance_label.as_deref(),
                    remote_workspace_id: &workspace.workspace_id,
                    idempotency_key: &scoped_idempotency_key,
                    title: Some(&title),
                },
            )?
        };
        if !created {
            let task_view = remote_delegation_to_task_view(&delegation, None);
            return Ok(serde_json::json!({
                "instanceId": delegation.instance_id,
                "taskRef": task_view.task_ref.as_uri(),
                "sessionRef": task_view.session_ref.as_ref().map(VibexUseRef::as_uri),
                "status": delegation.status.as_str(),
                "title": delegation.title,
                "replayed": true,
            }));
        }

        let runtime = Self::resolve_remote_runtime_selection(client.as_ref(), arguments).await?;
        let remote_session = if let Some(ref raw_sid) = reuse_session_ref {
            let parsed = VibexUseRef::parse(raw_sid).ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "session.sessionRef is invalid")
            })?;
            let sid = parsed.session_id().ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "session.sessionRef is not a session reference",
                )
            })?;
            client.open_session(sid).await?
        } else {
            match client
                .create_session(CreateAgentSessionRequest {
                    runtime: runtime.clone(),
                    workspace_root: workspace.root_path.clone(),
                    workspace_mode: WorkspaceMode::CurrentCheckout,
                    title: Some(title.clone()),
                    safety: Some(AgentSessionSafety::workspace_write_ask_on_risk()),
                    session_id: None,
                    defer_runtime_materialization: false,
                    tools: SessionToolSettings::default(),
                    side_chat_parent_session_id: None,
                })
                .await
            {
                Ok(session) => session,
                Err(error) => {
                    if let Ok(conn) = self.open() {
                        let _ = BotRemoteDelegationRepository::update_state(
                            &conn,
                            &delegation.id,
                            BotRemoteDelegationStatus::Failed,
                            None,
                            None,
                            Some(&error.message),
                        );
                    }
                    return Err(error);
                }
            }
        };

        let updated = {
            let conn = self.open()?;
            BotRemoteDelegationRepository::attach_remote_session(
                &conn,
                &delegation.id,
                &remote_session.id,
                BotRemoteDelegationStatus::Running,
            )?
        };

        if let Err(error) = client
            .send_message(
                SendAgentMessageRequest {
                    session_id: remote_session.id.clone(),
                    message_idempotency_key: format!("rdeleg:{}", delegation.id),
                    desired_runtime: runtime,
                    text: prompt,
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context: None,
                    provenance: MessageProvenance::human_input(),
                },
                Some(format!("rdeleg:{}", delegation.id)),
            )
            .await
        {
            if let Ok(conn) = self.open() {
                let _ = BotRemoteDelegationRepository::update_state(
                    &conn,
                    &delegation.id,
                    BotRemoteDelegationStatus::Failed,
                    None,
                    None,
                    Some(&error.message),
                );
            }
            return Err(error);
        }

        if let Some(pool) = self.peer_pool.get() {
            pool.ensure_pump(&instance_id);
            pool.notify_progress();
        }
        self.notify_progress();

        let task_ref =
            VibexUseRef::new_remote(&instance_id, VibexUseResourceKind::Task, &updated.id);
        let session_ref = VibexUseRef::remote_session(&instance_id, &remote_session.id);
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "taskRef": task_ref.as_uri(),
            "sessionRef": session_ref.as_uri(),
            "workspaceRef": VibexUseRef::remote_workspace(&instance_id, remote_session.workspace_id.as_str()).as_uri(),
            "status": updated.status.as_str(),
            "title": updated.title,
        }))
    }

    pub(super) async fn remote_get_session(
        &self,
        actor: &VibexUseActor,
        session_ref: VibexUseRef,
        instance_id: String,
    ) -> VibexResult<serde_json::Value> {
        let session_id = session_ref.session_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "sessionRef is not a session")
        })?;
        let delegation = {
            let conn = self.open()?;
            let (_, delegation) = self.enforce_remote_session_access(
                &conn,
                actor,
                &instance_id,
                &session_id,
                false,
                "inspect",
            )?;
            delegation
        };
        let client = self.require_peer_client(&instance_id)?;
        let session = client.open_session(session_id.clone()).await?;
        let supports_native_steering = client
            .native_steering_supported(session_id.clone())
            .await
            .unwrap_or(false);
        let tasks = delegation
            .as_ref()
            .map(|d| vec![remote_delegation_to_task_view(d, None)])
            .unwrap_or_default();
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "sessionRef": VibexUseRef::remote_session(&instance_id, &session.id).as_uri(),
            "workspaceRef": VibexUseRef::remote_workspace(&instance_id, session.workspace_id.as_str()).as_uri(),
            "title": session.title,
            "state": session.state,
            "agentId": session.agent_id,
            "supportsNativeSteering": supports_native_steering,
            "createdAtMs": session.created_at_ms,
            "updatedAtMs": session.updated_at_ms,
            "tasks": tasks,
        }))
    }

    pub(super) async fn remote_read_session(
        &self,
        actor: &VibexUseActor,
        session_ref: VibexUseRef,
        instance_id: String,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let session_id = session_ref.session_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "sessionRef is not a session")
        })?;
        {
            let conn = self.open()?;
            self.enforce_remote_session_access(
                &conn,
                actor,
                &instance_id,
                &session_id,
                false,
                "read",
            )?;
        }
        let after_sequence = optional_string(arguments, "cursor", 64)
            .and_then(|c| c.strip_prefix("seq:").and_then(|s| s.parse::<i64>().ok()));
        let max_items = bounded_usize(
            arguments,
            "maxItems",
            VIBEX_USE_DEFAULT_READ_ITEMS,
            VIBEX_USE_MAX_READ_ITEMS,
        );
        let client = self.require_peer_client(&instance_id)?;
        let page = client
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence,
                before_sequence: None,
                limit: u32::try_from(max_items).unwrap_or(50),
                max_turns: None,
                max_bytes: None,
            })
            .await?;

        let items: Vec<serde_json::Value> = page
            .items
            .iter()
            .map(project_remote_timeline_item)
            .collect();
        let next_cursor = page
            .items
            .last()
            .filter(|_| page.has_newer)
            .map(|item| format!("seq:{}", item.sequence));
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "sessionRef": VibexUseRef::remote_session(&instance_id, &session_id).as_uri(),
            "items": items,
            "nextCursor": next_cursor,
            "hasMore": page.has_newer,
        }))
    }

    pub(super) async fn remote_send_message(
        &self,
        actor: &VibexUseActor,
        session_ref: VibexUseRef,
        instance_id: String,
        delivery: VibexUseSendDelivery,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let text = required_string(arguments, "text", 64 * 1024)?;
        let session_id = session_ref.session_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "sessionRef is not a session")
        })?;
        let fingerprint = arguments_fingerprint(arguments);
        let (operation, claimed) = {
            let conn = self.open()?;
            self.reserve_operation(
                &conn,
                actor,
                VibexUseTool::SendMessage,
                &caller_key,
                &fingerprint,
                arguments,
            )?
        };
        if !claimed {
            let conn = self.open()?;
            return self.operation_view(&conn, &operation);
        }
        let (delegation, execution_provenance) = {
            let conn = self.open()?;
            let delegation = match self.enforce_remote_session_access(
                &conn,
                actor,
                &instance_id,
                &session_id,
                true,
                "send a message to",
            ) {
                Ok((_, delegation)) => delegation,
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            };
            let (actor_bot_id, actor_bot_name) =
                self.actor_bot_attribution(&conn, &actor.session_id);
            let provenance = MessageProvenance::DelegatedInput {
                actor_session_ref: VibexUseRef::session(&actor.session_id),
                task_ref: delegation.as_ref().map(|d| {
                    VibexUseRef::new_remote(&d.instance_id, VibexUseResourceKind::Task, &d.id)
                }),
                operation_ref: operation.operation_ref.clone(),
                actor_bot_id,
                actor_bot_name,
            };
            (delegation, provenance)
        };
        let client = match self.require_peer_client(&instance_id) {
            Ok(client) => client,
            Err(error) => {
                let conn = self.open()?;
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let session = match client.open_session(session_id.clone()).await {
            Ok(session) => session,
            Err(error) => {
                let conn = self.open()?;
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };

        let (current_operation_saved_delivery, already_interrupted_checkpoint) = {
            let conn = self.open()?;
            let current_op = VibexUseOperationRepository::get(&conn, &operation.id)?
                .unwrap_or_else(|| operation.clone());
            let saved_delivery = current_op
                .checkpoint
                .get("send_delivery_mode")
                .and_then(|raw| VibexUseSendDelivery::parse(raw));
            let interrupt_done = current_op
                .checkpoint
                .contains_key("send_interrupt_completed");
            (saved_delivery, interrupt_done)
        };
        let remote_steer_key = format!("rsteer:{}", operation.id.as_str());
        let remote_send_key = format!("rmsg:{}", operation.id.as_str());

        // Layer 1: Try native steering on remote peer (`steer` or `steer_or_interrupt`),
        // skipping if a prior attempt already checkpointed Layer 2 delivery/interrupt.
        let should_try_steer = !already_interrupted_checkpoint
            && match (current_operation_saved_delivery, delivery) {
                (Some(VibexUseSendDelivery::Steer), _) => true,
                (Some(_), _) => false,
                (None, VibexUseSendDelivery::Steer | VibexUseSendDelivery::SteerOrInterrupt) => {
                    true
                }
                (None, VibexUseSendDelivery::Queue | VibexUseSendDelivery::InterruptAndSend) => {
                    false
                }
            };
        let mut tried_steer = false;
        if should_try_steer {
            tried_steer = true;
            // Remote wire uses `HumanInput` provenance because the remote peer
            // does not share the caller's local `vibex_use_operations` table.
            let steer_result = client
                .steer_message(
                    SteerAgentMessageRequest {
                        session_id: session_id.clone(),
                        text: text.clone(),
                        attachments: Vec::new(),
                        correlation_id: None,
                        prompt_context: None,
                        provenance: MessageProvenance::human_input(),
                    },
                    Some(remote_steer_key),
                )
                .await;
            match steer_result {
                Ok(result) if result.outcome == SteerMessageOutcome::Injected => {
                    let conn = self.open()?;
                    VibexUseOperationRepository::set_checkpoint_once(
                        &conn,
                        &operation.id,
                        "send_delivery_mode",
                        VibexUseSendDelivery::Steer.as_str(),
                    )?;
                    self.record_operation_resource(
                        &conn,
                        &operation,
                        "session",
                        VibexUseRef::remote_session(&instance_id, &session_id),
                    )?;
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Succeeded,
                        None,
                    )?;
                    return Ok(serde_json::json!({
                        "instanceId": instance_id,
                        "sessionRef": VibexUseRef::remote_session(&instance_id, &session_id).as_uri(),
                        "operationRef": operation.operation_ref.as_uri(),
                        "status": "steered",
                        "delivery": VibexUseSendDelivery::Steer,
                        "interrupted": false,
                        "delivered": true,
                        "itemCount": result.items.len(),
                        "provenance": execution_provenance,
                    }));
                }
                Ok(_) if delivery == VibexUseSendDelivery::Steer => {
                    let conn = self.open()?;
                    let error = VibexError::conflict(
                        use_codes::SESSION_NOT_STEERABLE,
                        "remote session is not actively running and cannot be steered mid-turn; \
                         use delivery=queue or delivery=steer_or_interrupt instead",
                    );
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
                Err(error) => {
                    let mapped = map_steer_error(error);
                    let can_fallback = delivery == VibexUseSendDelivery::SteerOrInterrupt
                        && is_steer_fallback_eligible(&mapped);
                    if !can_fallback {
                        let conn = self.open()?;
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&mapped),
                        )?;
                        return Err(mapped);
                    }
                    // `steer_or_interrupt`: fall back to interrupt + send.
                }
                Ok(_) => {
                    // `steer_or_interrupt` received `PromptRequired`: fall back to Layer 2.
                }
            }
        }

        // Layer 2: Interrupt-before-send when requested (`steer_or_interrupt` fallback or
        // `interrupt_and_send`), guarded by an operation checkpoint so retries never
        // double-interrupt, and guarded by a remote idle suppression guard so the
        // peer event pump does not fire a spurious `remote_worker_wake`.
        let prioritized = matches!(
            delivery,
            VibexUseSendDelivery::SteerOrInterrupt | VibexUseSendDelivery::InterruptAndSend
        );
        let mut remote_idle_suppression = prioritized
            .then(|| {
                self.peer_pool.get().map(|pool| {
                    pool.begin_remote_idle_suppression(instance_id.clone(), session_id.clone())
                })
            })
            .flatten();

        let mut interrupted = false;
        let effective_delivery = if prioritized {
            let conn = self.open()?;
            VibexUseOperationRepository::set_checkpoint_once(
                &conn,
                &operation.id,
                "send_delivery_mode",
                VibexUseSendDelivery::InterruptAndSend.as_str(),
            )?;
            let already_interrupted = VibexUseOperationRepository::get(&conn, &operation.id)?
                .is_some_and(|op| op.checkpoint.contains_key("send_interrupt_completed"));
            drop(conn);
            if !already_interrupted {
                // Re-query the remote session state if Layer 1 steer was attempted
                // so we don't act on a stale pre-steer snapshot (e.g. if the turn
                // finished while steer was in flight).
                let current_state = if tried_steer {
                    match client.open_session(session_id.clone()).await {
                        Ok(refreshed) => refreshed.state,
                        Err(error) => {
                            let conn = self.open()?;
                            self.settle_operation(
                                &conn,
                                &operation,
                                VibexUseOperationState::Failed,
                                Some(&error),
                            )?;
                            return Err(error);
                        }
                    }
                } else {
                    session.state
                };
                let active = matches!(
                    current_state,
                    vibex_core::AgentSessionState::Running
                        | vibex_core::AgentSessionState::NeedsInput
                );
                if active {
                    if let Err(error) = client.interrupt(session_id.clone()).await {
                        let conn = self.open()?;
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&error),
                        )?;
                        return Err(error);
                    }
                    interrupted = true;
                }
                let conn = self.open()?;
                VibexUseOperationRepository::set_checkpoint_once(
                    &conn,
                    &operation.id,
                    "send_interrupted",
                    if interrupted { "true" } else { "false" },
                )?;
                VibexUseOperationRepository::set_checkpoint_once(
                    &conn,
                    &operation.id,
                    "send_interrupt_completed",
                    "true",
                )?;
            } else {
                let conn = self.open()?;
                interrupted = VibexUseOperationRepository::get(&conn, &operation.id)?
                    .and_then(|op| op.checkpoint.get("send_interrupted").cloned())
                    .is_some_and(|v| v == "true");
            }
            VibexUseSendDelivery::InterruptAndSend
        } else {
            let conn = self.open()?;
            VibexUseOperationRepository::set_checkpoint_once(
                &conn,
                &operation.id,
                "send_delivery_mode",
                VibexUseSendDelivery::Queue.as_str(),
            )?;
            VibexUseSendDelivery::Queue
        };

        let runtime_hint = serde_json::json!({ "agentId": session.agent_id.as_str() });
        let runtime = Self::resolve_remote_runtime_selection(client.as_ref(), &runtime_hint)
            .await
            .unwrap_or_else(|_| {
                SessionRuntimeSelection::agent_default(
                    session.agent_id.clone(),
                    vibex_core::AgentAuthContextId::new(),
                )
            });
        let user_delivery = if interrupted {
            UserMessageDelivery::Resend
        } else {
            UserMessageDelivery::Prompt
        };
        // Keep `provenance: MessageProvenance::human_input()` on the remote wire
        // (matching `remote_create_session` and `remote_delegate`): the remote
        // peer's `authorize_vibex_use_submission` validates `DelegatedInput`
        // against the remote DB's `vibex_use_operations` table, where the
        // caller's local `operation_id` does not exist.
        let items = match client
            .send_message(
                SendAgentMessageRequest {
                    session_id: session_id.clone(),
                    message_idempotency_key: remote_send_key.clone(),
                    desired_runtime: runtime,
                    text,
                    attachments: Vec::new(),
                    mentions: Vec::new(),
                    reasoning_effort: None,
                    correlation_id: None,
                    delivery: user_delivery,
                    prompt_context: None,
                    provenance: MessageProvenance::human_input(),
                },
                Some(remote_send_key),
            )
            .await
        {
            Ok(items) => items,
            Err(error) => {
                drop(remote_idle_suppression);
                let conn = self.open()?;
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        if let Some(d) = delegation
            && let Ok(conn) = self.open()
        {
            let _ = BotRemoteDelegationRepository::update_state(
                &conn,
                &d.id,
                BotRemoteDelegationStatus::Running,
                None,
                None,
                None,
            );
            if let Some(pool) = self.peer_pool.get() {
                pool.ensure_pump(&instance_id);
                pool.notify_progress();
            }
        }
        if let Some(guard) = remote_idle_suppression.as_mut() {
            guard.arm_post_send_verification();
        }
        drop(remote_idle_suppression);
        let conn = self.open()?;
        VibexUseOperationRepository::set_checkpoint_once(
            &conn,
            &operation.id,
            "send_delivery_mode",
            effective_delivery.as_str(),
        )?;
        self.record_operation_resource(
            &conn,
            &operation,
            "session",
            VibexUseRef::remote_session(&instance_id, &session_id),
        )?;
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "sessionRef": VibexUseRef::remote_session(&instance_id, &session_id).as_uri(),
            "operationRef": operation.operation_ref.as_uri(),
            "status": "enqueued",
            "delivery": effective_delivery,
            "interrupted": interrupted,
            "delivered": true,
            "itemCount": items.len(),
            "provenance": execution_provenance,
        }))
    }

    pub(super) async fn remote_interrupt(
        &self,
        actor: &VibexUseActor,
        session_ref: VibexUseRef,
        instance_id: String,
    ) -> VibexResult<serde_json::Value> {
        let session_id = session_ref.session_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "sessionRef is not a session")
        })?;
        {
            let conn = self.open()?;
            self.enforce_remote_session_access(
                &conn,
                actor,
                &instance_id,
                &session_id,
                true,
                "interrupt",
            )?;
        }
        let client = self.require_peer_client(&instance_id)?;
        let interrupted = client.interrupt(session_id.clone()).await?;
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "sessionRef": VibexUseRef::remote_session(&instance_id, &session_id).as_uri(),
            "interrupted": interrupted,
        }))
    }

    pub(super) async fn remote_cancel_task(
        &self,
        actor: &VibexUseActor,
        task_ref: VibexUseRef,
        instance_id: String,
    ) -> VibexResult<serde_json::Value> {
        let delegation = {
            let conn = self.open()?;
            let bot_id = self.require_caller_bot(&conn, actor)?;
            let row =
                BotRemoteDelegationRepository::get(&conn, &task_ref.id)?.ok_or_else(|| {
                    VibexError::new(
                        ErrorCategory::Permission,
                        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                        "remote task not found",
                    )
                })?;
            if row.bot_id != bot_id || row.instance_id != instance_id {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "remote task not found",
                ));
            }
            row
        };
        if delegation.status.is_terminal() {
            return Ok(serde_json::json!({
                "instanceId": instance_id,
                "taskRef": task_ref.as_uri(),
                "phase": remote_delegation_phase(delegation.status),
                "cancelled": false,
            }));
        }
        if let Some(remote_sid) = delegation.remote_session_id.clone()
            && let Ok(client) = self.require_peer_client(&instance_id)
        {
            let _ = client.interrupt(remote_sid).await;
        }
        {
            let conn = self.open()?;
            let _ = BotRemoteDelegationRepository::update_state(
                &conn,
                &delegation.id,
                BotRemoteDelegationStatus::Canceled,
                None,
                None,
                None,
            );
        }
        if let Some(pool) = self.peer_pool.get() {
            pool.notify_progress();
        }
        self.notify_progress();
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "taskRef": task_ref.as_uri(),
            "phase": DelegationTaskPhase::Cancelled,
            "cancelled": true,
        }))
    }

    /// Collects remote delegations visible to `actor` for `vibex_get_tasks`.
    pub(super) fn remote_task_views(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        explicit_remote_refs: &[VibexUseRef],
        include_finished: bool,
    ) -> VibexResult<Vec<DelegationTaskView>> {
        let Some(bot_id) = Self::caller_bot_id(conn, actor)? else {
            return Ok(Vec::new());
        };
        let records = if !explicit_remote_refs.is_empty() {
            let mut list = Vec::new();
            for reference in explicit_remote_refs {
                if let Some(row) = BotRemoteDelegationRepository::get(conn, &reference.id)?
                    && row.bot_id == bot_id
                    && (include_finished || !row.status.is_terminal())
                {
                    list.push(row);
                }
            }
            list
        } else {
            BotRemoteDelegationRepository::list(conn, Some(&bot_id), include_finished)?
                .into_iter()
                .filter(|row| row.parent_session_id == actor.session_id)
                .collect()
        };

        let pending_approvals = BotRemoteApprovalRepository::list_pending(conn, Some(&bot_id))?;
        Ok(records
            .iter()
            .map(|row| {
                let pending_id = pending_approvals
                    .iter()
                    .find(|a| a.delegation_id == row.id)
                    .map(|a| a.local_approval_id.clone());
                remote_delegation_to_task_view(row, pending_id)
            })
            .collect())
    }

    /// Collects remote delegations for `vibex_wait` snapshot evaluation.
    /// Returns `(views, any_settled, any_attention)`.
    pub(super) fn remote_wait_views(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        task_refs: &[VibexUseRef],
        session_refs: &[VibexUseRef],
    ) -> VibexResult<(Vec<DelegationTaskView>, bool, bool)> {
        let Some(bot_id) = Self::caller_bot_id(conn, actor)? else {
            return Ok((Vec::new(), false, false));
        };
        let mut records = Vec::new();
        let mut seen = HashSet::new();

        for reference in task_refs {
            if reference.is_remote()
                && let Some(row) = BotRemoteDelegationRepository::get(conn, &reference.id)?
                && row.bot_id == bot_id
                && seen.insert(row.id.clone())
            {
                records.push(row);
            }
        }
        for reference in session_refs {
            if let Some(inst) = reference.instance_id.as_deref()
                && let Some(sid) = reference.session_id()
                && let Some(row) =
                    BotRemoteDelegationRepository::get_by_remote_session(conn, inst, &sid)?
                && row.bot_id == bot_id
                && seen.insert(row.id.clone())
            {
                records.push(row);
            }
        }
        if task_refs.is_empty() && session_refs.is_empty() {
            for row in BotRemoteDelegationRepository::list(conn, Some(&bot_id), true)? {
                if row.parent_session_id == actor.session_id && seen.insert(row.id.clone()) {
                    records.push(row);
                }
            }
        }

        let pending_approvals = BotRemoteApprovalRepository::list_pending(conn, Some(&bot_id))?;
        let mut any_settled = false;
        let mut any_attention = false;
        let views = records
            .iter()
            .map(|row| {
                if row.status.is_terminal() {
                    any_settled = true;
                }
                if row.status == BotRemoteDelegationStatus::BlockedApproval {
                    any_attention = true;
                }
                let pending_id = pending_approvals
                    .iter()
                    .find(|a| a.delegation_id == row.id)
                    .map(|a| a.local_approval_id.clone());
                remote_delegation_to_task_view(row, pending_id)
            })
            .collect();
        Ok((views, any_settled, any_attention))
    }

    /// Collects pending remote approval cards for `vibex_read_approvals`.
    pub(super) fn remote_approval_cards(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        explicit_remote_task_ids: Option<&HashSet<String>>,
        remaining_capacity: usize,
    ) -> VibexResult<Vec<ApprovalCardView>> {
        if remaining_capacity == 0 {
            return Ok(Vec::new());
        }
        let Some(bot_id) = Self::caller_bot_id(conn, actor)? else {
            return Ok(Vec::new());
        };
        let pending = BotRemoteApprovalRepository::list_pending(conn, Some(&bot_id))?;
        let mut cards = Vec::new();
        for approval in pending {
            if cards.len() >= remaining_capacity {
                break;
            }
            if let Some(filter) = explicit_remote_task_ids
                && !filter.contains(&approval.delegation_id)
            {
                continue;
            }
            let Some(delegation) =
                BotRemoteDelegationRepository::get(conn, &approval.delegation_id)?
            else {
                continue;
            };
            if delegation.parent_session_id != actor.session_id {
                continue;
            }
            let title = approval
                .payload_json
                .get("title")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Remote approval required");
            let detail = approval
                .payload_json
                .get("detail")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Approval required by remote worker");
            let body = format!(
                "[Remote instance: @{}]\n{}\n{}",
                approval.instance_id, title, detail
            );
            let (body, truncated) = bounded_chars(&body, VIBEX_USE_APPROVAL_READ_CHARS);
            cards.push(ApprovalCardView {
                request_id: approval.local_approval_id.clone(),
                task_ref: VibexUseRef::new_remote(
                    &approval.instance_id,
                    VibexUseResourceKind::Task,
                    &approval.delegation_id,
                ),
                child_session_ref: VibexUseRef::remote_session(
                    &approval.instance_id,
                    &approval.remote_session_id,
                ),
                risk_category: format!("{:?}", approval.approval_kind),
                title: bounded_chars(title, VIBEX_USE_TITLE_CHARS).0,
                fenced: fence_untrusted_approval(&body),
                truncated,
                may_answer: false,
                options: Vec::new(),
                escalate_reason: Some(
                    "remote worker approvals bubble to the owner's Needs You queue for human decision"
                        .to_string(),
                ),
                requested_at_ms: approval.created_at_ms,
                expires_at_ms: None,
            });
        }
        Ok(cards)
    }

    pub(super) async fn remote_decide_approval(
        &self,
        actor: &VibexUseActor,
        task_ref: VibexUseRef,
        instance_id: String,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let request_id = required_string(arguments, "requestId", 256)?;
        let decision = required_string(arguments, "decision", 32)?;
        let reason = optional_string(arguments, "reason", 2_000);
        let response = match decision.as_str() {
            "approve" => PermissionResponseKind::Approve,
            "deny" => PermissionResponseKind::Deny,
            _ => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "decision must be approve or deny",
                ));
            }
        };
        {
            let conn = self.open()?;
            let bot_id = self.require_caller_bot(&conn, actor)?;
            let approval =
                BotRemoteApprovalRepository::get(&conn, &request_id)?.ok_or_else(|| {
                    VibexError::new(
                        ErrorCategory::Permission,
                        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                        "remote approval request not found",
                    )
                })?;
            if approval.bot_id != bot_id
                || approval.instance_id != instance_id
                || approval.delegation_id != task_ref.id
            {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "remote approval request does not match taskRef",
                ));
            }
            if approval.status != BotRemoteApprovalStatus::Pending {
                return Err(VibexError::conflict(
                    use_codes::SCOPE_DENIED,
                    "that remote approval card has already been resolved",
                ));
            }
            if response == PermissionResponseKind::Approve {
                self.enforce_bot_code_mutation_authority(
                    &conn,
                    actor,
                    "approve a remote worker permission request",
                )?;
            }
        }

        let bots = self.bots.get().ok_or_else(|| {
            VibexError::capability("bot_service_unavailable", "Bot service is unavailable")
        })?;
        let updated = bots
            .resolve_remote_approval(&request_id, response, reason)
            .await?;
        Ok(serde_json::json!({
            "instanceId": instance_id,
            "taskRef": task_ref.as_uri(),
            "requestId": updated.local_approval_id,
            "status": updated.status.as_str(),
            "decision": decision,
        }))
    }
}

fn project_remote_timeline_item(item: &TimelineItem) -> serde_json::Value {
    let (role, text) = match &item.payload {
        TimelinePayload::UserMessage(msg) => ("user", msg.text.clone()),
        TimelinePayload::AgentMessage(msg) => ("assistant", msg.text.clone()),
        TimelinePayload::AgentMessageDelta(msg) => ("assistant_delta", msg.text_delta.clone()),
        TimelinePayload::Reasoning(r) => ("reasoning", r.text.clone()),
        TimelinePayload::ToolCall(tc) => {
            ("tool_call", format!("{} ({:?})", tc.tool_name, tc.status))
        }
        TimelinePayload::Command(cmd) => ("command", format!("{} ({:?})", cmd.command, cmd.status)),
        TimelinePayload::PermissionRequest(req) => (
            "permission_request",
            format!("{} ({:?})", req.title, req.status),
        ),
        TimelinePayload::PermissionResolution(res) => {
            ("permission_resolution", format!("{:?}", res.response))
        }
        TimelinePayload::Error(err) => ("error", err.message.clone()),
        TimelinePayload::SystemNotice(notice) => ("system", notice.message.clone()),
        other => ("event", format!("{:?}", other.kind())),
    };
    let (bounded, truncated) = bounded_chars(&text, 4_000);
    serde_json::json!({
        "sequence": item.sequence,
        "role": role,
        "text": bounded,
        "truncated": truncated,
        "timestampMs": item.timestamp_ms,
    })
}
