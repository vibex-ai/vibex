//! Core `OperatorService`: authentication, scope + workspace/agent allowlist
//! enforcement, payload-fingerprinted idempotency, rate limiting, audit logging,
//! live event fan-out, and dispatch across all registered Operator tools.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use base64::Engine as _;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::AsyncReadExt as _;
use tokio::sync::broadcast;
use vibex_core::{
    AgentSession, AutomationGraph, AutomationGraphStatus, ErrorCategory, FetchTimelineItemRequest,
    GitBlameRequest, GitCommitDetailRequest, ImportCloneSessionEntry,
    MAX_CLONE_SESSIONS_PER_BUNDLE, OperatorAckTeamEventsToolRequest, OperatorAgentAuthActionKind,
    OperatorAgentAuthActionToolRequest, OperatorAgentAuthLoginToolRequest,
    OperatorAgentAuthStatusToolRequest, OperatorAuditId, OperatorAuditListRequest,
    OperatorAuditOutcome, OperatorAuditRecord, OperatorAutomationRefRequest,
    OperatorBindModelProviderToolRequest, OperatorBindModelRouteToolRequest,
    OperatorCancelAutomationRunToolRequest, OperatorCloneSessionsToolRequest, OperatorConfig,
    OperatorContinueTurnToolRequest, OperatorControlGoalToolRequest,
    OperatorControlTeamTaskToolRequest, OperatorCreateAutomationToolRequest,
    OperatorCreateCustomAgentToolRequest, OperatorCreateDirectoryToolRequest,
    OperatorCreateFolderToolRequest, OperatorCreateModelProviderToolRequest,
    OperatorCreateModelRouteToolRequest, OperatorCreateProviderProfileToolRequest,
    OperatorCreateScheduledMessageRequest, OperatorCreateScheduledMessageResponse,
    OperatorCreateScheduledTaskToolRequest, OperatorCreateSessionToolRequest,
    OperatorDelegateToolRequest, OperatorDeleteCustomAgentToolRequest,
    OperatorDeleteFolderToolRequest, OperatorDeleteModelProviderToolRequest,
    OperatorDeleteModelRouteToolRequest, OperatorDeletePathToolRequest,
    OperatorDeleteProviderProfileToolRequest, OperatorEmptyRequest, OperatorEvent,
    OperatorEventKind, OperatorExportSessionCloneBundleToolRequest,
    OperatorFetchTimelineToolRequest, OperatorForkSessionToolRequest, OperatorGetUsageRequest,
    OperatorGitBranchCheckoutToolRequest, OperatorGitBranchCreateToolRequest,
    OperatorGitCommitToolRequest, OperatorGitDiffToolRequest, OperatorGitLogToolRequest,
    OperatorGitMergeToolRequest, OperatorGitRebaseToolRequest, OperatorGitRemoteActionToolRequest,
    OperatorGitStageToolRequest, OperatorGitStashToolRequest,
    OperatorImportSessionCloneBundleToolRequest, OperatorIssueTokenRequest,
    OperatorIssueTokenToolRequest, OperatorIssuedToken, OperatorListAgentsToolRequest,
    OperatorListAutomationRunsToolRequest, OperatorListAutomationsToolRequest,
    OperatorListFilesToolRequest, OperatorListMessageQueueRequest,
    OperatorListMessageQueueResponse, OperatorListPendingApprovalsRequest,
    OperatorListProvidersToolRequest, OperatorListRuntimeOptionsRequest,
    OperatorListScheduledMessagesRequest, OperatorListScheduledMessagesResponse,
    OperatorListScheduledTaskRunsToolRequest, OperatorListScheduledTasksToolRequest,
    OperatorListSessionsRequest, OperatorManageAgentInstallToolRequest,
    OperatorManageMessageQueueRequest, OperatorManageMessageQueueResponse,
    OperatorManageRemoteInstanceToolRequest, OperatorManageScheduledMessageRequest,
    OperatorManageScheduledMessageResponse, OperatorManageSshConnectionToolRequest,
    OperatorManageWslConnectionToolRequest, OperatorMessageDeliveryDisposition,
    OperatorMessageQueueAction, OperatorMessageQueueItem, OperatorModelProviderBindingAction,
    OperatorModelProviderRefRequest, OperatorModelRouteBindAction,
    OperatorMoveSidebarItemsToolRequest, OperatorMutateProviderSecretToolRequest,
    OperatorPendingApprovalsResponse, OperatorPinSessionToolRequest, OperatorPollEventsRequest,
    OperatorPrincipal, OperatorPrincipalId, OperatorPrincipalIdToolRequest,
    OperatorQueuedMessageDeliveryKind, OperatorReadFileToolRequest,
    OperatorReadTimelineAttachmentToolRequest, OperatorRemoteInstanceAction,
    OperatorRenameFolderToolRequest, OperatorRenamePathToolRequest,
    OperatorRenameSessionToolRequest, OperatorResolveElicitationToolRequest,
    OperatorResolvePermissionToolRequest, OperatorRotateTokenRequest,
    OperatorRunAutomationToolRequest, OperatorScheduledMessageAction, OperatorScheduledMessageItem,
    OperatorScheduledTaskRefRequest, OperatorSearchFilesToolRequest,
    OperatorSendMessageToolRequest, OperatorSessionCloneArtifactAction, OperatorSessionCloneScope,
    OperatorSessionMessageQueueState, OperatorSessionRefRequest, OperatorSessionTreeToolRequest,
    OperatorSetAgentModelSourceDefaultToolRequest, OperatorSetRuntimeToolRequest,
    OperatorSetScheduledTaskStatusToolRequest, OperatorSshConnectionAction, OperatorStatusSnapshot,
    OperatorTeamSnapshotToolRequest, OperatorTimelineAttachmentContent, OperatorTokenSecret,
    OperatorToolDescriptor, OperatorTransferSessionCloneArtifactToolRequest,
    OperatorUpdateAgentConfigToolRequest, OperatorUpdateAutomationToolRequest,
    OperatorUpdateConfigToolRequest, OperatorUpdateModelProviderToolRequest,
    OperatorUpdateModelRouteToolRequest, OperatorUpdatePrincipalRequest,
    OperatorUpdateProviderProfileToolRequest, OperatorUpdateScheduledTaskToolRequest,
    OperatorUsageResponse, OperatorWorkspaceRefRequest, OperatorWriteFileToolRequest,
    OperatorWslConnectionAction, ProviderProfileDefaultScope, RemoteSidebarItemKind,
    RemoteSidebarOrganizationMutation, RemoteSidebarOrganizationSnapshot, ScheduledTask,
    ScheduledTaskStatus, SessionCloneExportRequest, SessionCloneImportRequest, TimelineItem,
    TimelinePage, TimelinePayload, VibexError, VibexResult, VibexSessionId, WorkspaceId,
    WorkspaceMode, agent_id_for_provider_kind, operator_tool_descriptor, operator_tool_registry,
    tool_names, unix_timestamp_ms,
};
use vibex_db::{OperatorDb, OperatorIdempotencyOutcome, fingerprint_operator_payload};

use crate::policy::{evaluate_elicitation_policy, evaluate_permission_policy};
use crate::port::{OperatorCallContext, OperatorPort};
use crate::rate_limit::OperatorRateLimiter;

const DEFAULT_ATTACHMENT_MAX_BYTES: usize = 10 * 1024 * 1024;
const HARD_ATTACHMENT_MAX_BYTES: usize = 20 * 1024 * 1024;
const MAX_TEXT_DECODE_BYTES: usize = 1024 * 1024;
const INLINE_ATTACHMENT_PER_ITEM_MAX_BYTES: usize = 4 * 1024 * 1024;
const INLINE_ATTACHMENTS_TOTAL_MAX_BYTES: usize = 12 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorCallSurface {
    Http,
    McpHttp,
    McpStdio,
    Cli,
}

impl OperatorCallSurface {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::McpHttp => "mcp_http",
            Self::McpStdio => "mcp_stdio",
            Self::Cli => "cli",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OperatorToolInvocationOutcome {
    pub audit_id: OperatorAuditId,
    pub result: VibexResult<serde_json::Value>,
}

pub struct OperatorService {
    db: OperatorDb,
    port: Arc<dyn OperatorPort>,
    rate_limiter: OperatorRateLimiter,
    live_events_tx: broadcast::Sender<OperatorEvent>,
    revocations_tx: broadcast::Sender<OperatorPrincipalId>,
    endpoint_state: RwLock<Option<String>>,
}

impl OperatorService {
    pub fn new(db: OperatorDb, port: Arc<dyn OperatorPort>) -> Arc<Self> {
        let (live_events_tx, _) = broadcast::channel(512);
        let (revocations_tx, _) = broadcast::channel(64);
        Arc::new(Self {
            db,
            port,
            rate_limiter: OperatorRateLimiter::new(),
            live_events_tx,
            revocations_tx,
            endpoint_state: RwLock::new(None),
        })
    }

    pub fn db(&self) -> &OperatorDb {
        &self.db
    }

    pub fn port(&self) -> &Arc<dyn OperatorPort> {
        &self.port
    }

    pub fn set_bound_endpoint(&self, endpoint: Option<String>) {
        *self
            .endpoint_state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = endpoint;
    }

    pub fn bound_endpoint(&self) -> Option<String> {
        self.endpoint_state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<OperatorEvent> {
        self.live_events_tx.subscribe()
    }

    pub fn subscribe_revocations(&self) -> broadcast::Receiver<OperatorPrincipalId> {
        self.revocations_tx.subscribe()
    }

    // -----------------------------------------------------------------------
    // Administrative API (Settings UI, Remote RPC, CLI)
    // -----------------------------------------------------------------------

    pub fn status(&self) -> VibexResult<OperatorStatusSnapshot> {
        let config = self.db.load_config()?;
        let endpoint = self.bound_endpoint();
        let active_principals = self.db.count_active_principals(unix_timestamp_ms())?;
        Ok(OperatorStatusSnapshot {
            config,
            running: endpoint.is_some(),
            endpoint,
            active_principals,
        })
    }

    pub fn update_config(&self, config: &OperatorConfig) -> VibexResult<OperatorConfig> {
        self.db.save_config(config)
    }

    pub fn list_principals(&self) -> VibexResult<Vec<OperatorPrincipal>> {
        self.db.list_principals()
    }

    pub fn get_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<Option<OperatorPrincipal>> {
        self.db.get_principal(principal_id)
    }

    pub fn issue_token(
        &self,
        request: &OperatorIssueTokenRequest,
    ) -> VibexResult<OperatorIssuedToken> {
        self.db.issue_token(request)
    }

    pub fn rotate_token(
        &self,
        request: &OperatorRotateTokenRequest,
    ) -> VibexResult<OperatorIssuedToken> {
        self.db.rotate_token(request)
    }

    pub fn update_principal(
        &self,
        request: &OperatorUpdatePrincipalRequest,
    ) -> VibexResult<OperatorPrincipal> {
        self.db.update_principal(request)
    }

    pub fn revoke_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorPrincipal> {
        let revoked = self.db.revoke_principal(principal_id)?;
        self.notify_external_revocation(principal_id);
        Ok(revoked)
    }

    pub fn delete_principal(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorPrincipal> {
        let deleted = self.db.delete_principal(principal_id)?;
        self.notify_external_revocation(principal_id);
        Ok(deleted)
    }

    pub fn reveal_token_secret(
        &self,
        principal_id: &OperatorPrincipalId,
    ) -> VibexResult<OperatorTokenSecret> {
        self.db.reveal_token_secret(principal_id)
    }

    pub async fn read_timeline_attachment_raw_with_bearer(
        &self,
        surface: OperatorCallSurface,
        bearer_token: Option<&str>,
        request: OperatorReadTimelineAttachmentToolRequest,
    ) -> (
        OperatorAuditId,
        VibexResult<(OperatorTimelineAttachmentContent, Vec<u8>)>,
    ) {
        let args = match serde_json::to_value(&request) {
            Ok(val) => val,
            Err(err) => {
                return (
                    OperatorAuditId::new(),
                    Err(VibexError::process(
                        "operator_serialize_failed",
                        format!("failed to serialize attachment read request: {err}"),
                    )),
                );
            }
        };
        let outcome = self
            .call_with_bearer(
                surface,
                bearer_token,
                tool_names::READ_TIMELINE_ATTACHMENT,
                args,
            )
            .await;
        let audit_id = outcome.audit_id;
        let result = outcome.result.and_then(|value| {
            let content: OperatorTimelineAttachmentContent = serde_json::from_value(value)
                .map_err(|err| {
                    VibexError::process(
                        "operator_attachment_decode_failed",
                        format!("failed to decode timeline attachment payload: {err}"),
                    )
                })?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(&content.data_base64)
                .map_err(|err| {
                    VibexError::process(
                        "operator_attachment_base64_failed",
                        format!("failed to decode attachment base64: {err}"),
                    )
                })?;
            Ok((content, bytes))
        });
        (audit_id, result)
    }

    pub fn notify_external_revocation(&self, principal_id: &OperatorPrincipalId) {
        self.rate_limiter.clear_principal(principal_id);
        let _ = self.revocations_tx.send(principal_id.clone());
    }

    pub fn list_audit(
        &self,
        request: &OperatorAuditListRequest,
    ) -> VibexResult<Vec<OperatorAuditRecord>> {
        self.db.list_audit(request)
    }

    pub fn authenticate_bearer(&self, raw_token: &str) -> VibexResult<OperatorPrincipal> {
        let (principal, _token) = self.db.authenticate_token(raw_token, unix_timestamp_ms())?;
        Ok(principal)
    }

    pub fn tool_registry(&self) -> Vec<OperatorToolDescriptor> {
        operator_tool_registry()
    }

    pub fn tools_for_principal(
        &self,
        principal: &OperatorPrincipal,
    ) -> Vec<OperatorToolDescriptor> {
        operator_tool_registry()
            .into_iter()
            .filter(|desc| principal.has_scope(desc.required_scope))
            .collect()
    }

    pub fn emit_event(
        &self,
        kind: OperatorEventKind,
        session_id: Option<VibexSessionId>,
        workspace_root: Option<String>,
        agent_id: Option<String>,
        payload: serde_json::Value,
    ) -> VibexResult<OperatorEvent> {
        let event = self
            .db
            .append_event(kind, session_id, workspace_root, agent_id, payload)?;
        let _ = self.live_events_tx.send(event.clone());
        Ok(event)
    }

    // -----------------------------------------------------------------------
    // Tool invocation entrypoints
    // -----------------------------------------------------------------------

    pub async fn call_with_bearer(
        &self,
        surface: OperatorCallSurface,
        bearer_token: Option<&str>,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> OperatorToolInvocationOutcome {
        let started = Instant::now();
        let audit_id = OperatorAuditId::new();
        let raw_token = match bearer_token.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tok) => tok,
            None => {
                let err = VibexError::permission(
                    "operator_token_missing",
                    "missing Authorization: Bearer <operator-token> header",
                );
                self.record_audit(
                    &audit_id,
                    None,
                    tool_name,
                    surface,
                    None,
                    &err_outcome(&err),
                    Some(&err.code),
                    started.elapsed().as_millis() as u64,
                    serde_json::json!({ "surface": surface.as_str(), "stage": "auth" }),
                );
                return OperatorToolInvocationOutcome {
                    audit_id,
                    result: Err(err),
                };
            }
        };

        let principal = match self.authenticate_bearer(raw_token) {
            Ok(p) => p,
            Err(err) => {
                self.record_audit(
                    &audit_id,
                    None,
                    tool_name,
                    surface,
                    None,
                    &OperatorAuditOutcome::Denied,
                    Some(&err.code),
                    started.elapsed().as_millis() as u64,
                    serde_json::json!({ "surface": surface.as_str(), "stage": "auth" }),
                );
                return OperatorToolInvocationOutcome {
                    audit_id,
                    result: Err(err),
                };
            }
        };

        Box::pin(self.call_as_principal_with_audit(
            surface, principal, audit_id, started, tool_name, arguments,
        ))
        .await
    }

    pub async fn call_as_principal(
        &self,
        surface: OperatorCallSurface,
        principal: OperatorPrincipal,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> OperatorToolInvocationOutcome {
        Box::pin(self.call_as_principal_with_audit(
            surface,
            principal,
            OperatorAuditId::new(),
            Instant::now(),
            tool_name,
            arguments,
        ))
        .await
    }

    async fn call_as_principal_with_audit(
        &self,
        surface: OperatorCallSurface,
        principal: OperatorPrincipal,
        audit_id: OperatorAuditId,
        started: Instant,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> OperatorToolInvocationOutcome {
        let now_ms = unix_timestamp_ms();
        let args = if arguments.is_null() {
            serde_json::Value::Object(serde_json::Map::new())
        } else {
            arguments
        };
        let extracted_session_id = extract_session_id_hint(&args);
        let idempotency_key = extract_idempotency_key(&args);

        if !principal.is_usable_at(now_ms) {
            let err = VibexError::permission(
                "operator_principal_inactive",
                "operator principal is revoked or expired",
            );
            self.record_audit(
                &audit_id,
                Some(&principal.principal_id),
                tool_name,
                surface,
                extracted_session_id.as_ref(),
                &OperatorAuditOutcome::Denied,
                Some(&err.code),
                started.elapsed().as_millis() as u64,
                serde_json::json!({ "surface": surface.as_str() }),
            );
            return OperatorToolInvocationOutcome {
                audit_id,
                result: Err(err),
            };
        }

        let Some(descriptor) = operator_tool_descriptor(tool_name) else {
            let err = VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{tool_name}`"),
            );
            self.record_audit(
                &audit_id,
                Some(&principal.principal_id),
                tool_name,
                surface,
                extracted_session_id.as_ref(),
                &OperatorAuditOutcome::Error,
                Some(&err.code),
                started.elapsed().as_millis() as u64,
                serde_json::json!({ "surface": surface.as_str() }),
            );
            return OperatorToolInvocationOutcome {
                audit_id,
                result: Err(err),
            };
        };

        if !principal.has_scope(descriptor.required_scope) {
            let err = VibexError::permission(
                "operator_scope_denied",
                format!(
                    "operator principal lacks required scope `{}` for `{tool_name}`",
                    descriptor.required_scope.as_str()
                ),
            );
            self.record_audit(
                &audit_id,
                Some(&principal.principal_id),
                tool_name,
                surface,
                extracted_session_id.as_ref(),
                &OperatorAuditOutcome::Denied,
                Some(&err.code),
                started.elapsed().as_millis() as u64,
                serde_json::json!({
                    "surface": surface.as_str(),
                    "requiredScope": descriptor.required_scope.as_str(),
                }),
            );
            return OperatorToolInvocationOutcome {
                audit_id,
                result: Err(err),
            };
        }

        let default_limit = self
            .db
            .load_config()
            .map(|c| c.rate_limit_per_minute)
            .unwrap_or(60);
        let limit = principal.rate_limit_per_minute.unwrap_or(default_limit);
        if let Err(err) = self.rate_limiter.check_and_record(
            &principal.principal_id,
            limit,
            descriptor.exempt_from_rate_limit,
            now_ms,
        ) {
            self.record_audit(
                &audit_id,
                Some(&principal.principal_id),
                tool_name,
                surface,
                extracted_session_id.as_ref(),
                &OperatorAuditOutcome::Denied,
                Some(&err.code),
                started.elapsed().as_millis() as u64,
                serde_json::json!({ "surface": surface.as_str(), "rateLimited": true }),
            );
            return OperatorToolInvocationOutcome {
                audit_id,
                result: Err(err),
            };
        }

        // Idempotency check for mutating tools carrying `idempotencyKey`.
        let reserved_key = if descriptor.mutating {
            if let Some(ref key) = idempotency_key {
                let fp = fingerprint_operator_payload(tool_name, &args);
                match self.db.reserve_or_replay_idempotency(
                    &principal.principal_id,
                    tool_name,
                    key,
                    &fp,
                    now_ms,
                ) {
                    Ok(OperatorIdempotencyOutcome::Replay(cached)) => {
                        self.record_audit(
                            &audit_id,
                            Some(&principal.principal_id),
                            tool_name,
                            surface,
                            extracted_session_id.as_ref(),
                            &OperatorAuditOutcome::Ok,
                            None,
                            started.elapsed().as_millis() as u64,
                            serde_json::json!({
                                "surface": surface.as_str(),
                                "idempotencyKey": key,
                                "replayed": true,
                            }),
                        );
                        return OperatorToolInvocationOutcome {
                            audit_id,
                            result: Ok(cached),
                        };
                    }
                    Ok(OperatorIdempotencyOutcome::Reserved) => Some(key.clone()),
                    Err(err) => {
                        self.record_audit(
                            &audit_id,
                            Some(&principal.principal_id),
                            tool_name,
                            surface,
                            extracted_session_id.as_ref(),
                            &err_outcome(&err),
                            Some(&err.code),
                            started.elapsed().as_millis() as u64,
                            serde_json::json!({
                                "surface": surface.as_str(),
                                "idempotencyKey": key,
                            }),
                        );
                        return OperatorToolInvocationOutcome {
                            audit_id,
                            result: Err(err),
                        };
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        let ctx = OperatorCallContext {
            principal: principal.clone(),
            audit_id: audit_id.clone(),
            idempotency_key: idempotency_key.clone(),
        };

        let dispatch_result = Box::pin(self.dispatch_tool(&ctx, tool_name, args)).await;

        match &dispatch_result {
            Ok(val) => {
                if let Some(ref key) = reserved_key {
                    let _ = self.db.store_idempotency_response(
                        &principal.principal_id,
                        tool_name,
                        key,
                        val,
                    );
                }
                self.record_audit(
                    &audit_id,
                    Some(&principal.principal_id),
                    tool_name,
                    surface,
                    extracted_session_id.as_ref(),
                    &OperatorAuditOutcome::Ok,
                    None,
                    started.elapsed().as_millis() as u64,
                    serde_json::json!({
                        "surface": surface.as_str(),
                        "idempotencyKey": idempotency_key,
                    }),
                );
            }
            Err(err) => {
                if let Some(ref key) = reserved_key {
                    let _ = self.db.release_idempotency_reservation(
                        &principal.principal_id,
                        tool_name,
                        key,
                    );
                }
                self.record_audit(
                    &audit_id,
                    Some(&principal.principal_id),
                    tool_name,
                    surface,
                    extracted_session_id.as_ref(),
                    &err_outcome(err),
                    Some(&err.code),
                    started.elapsed().as_millis() as u64,
                    serde_json::json!({
                        "surface": surface.as_str(),
                        "idempotencyKey": idempotency_key,
                        "message": err.message,
                    }),
                );
            }
        }

        OperatorToolInvocationOutcome {
            audit_id,
            result: dispatch_result,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_audit(
        &self,
        audit_id: &OperatorAuditId,
        principal_id: Option<&OperatorPrincipalId>,
        tool_name: &str,
        _surface: OperatorCallSurface,
        session_id: Option<&VibexSessionId>,
        outcome: &OperatorAuditOutcome,
        error_code: Option<&str>,
        duration_ms: u64,
        summary: serde_json::Value,
    ) {
        let record = OperatorAuditRecord {
            audit_id: audit_id.clone(),
            principal_id: principal_id.cloned(),
            tool_name: tool_name.to_string(),
            session_id: session_id.cloned(),
            outcome: *outcome,
            error_code: error_code.map(str::to_string),
            duration_ms,
            summary,
            created_at_ms: unix_timestamp_ms(),
        };
        if let Err(err) = self.db.append_audit(&record) {
            tracing::warn!(error = %err, tool_name, "failed to persist operator audit record");
        }
    }

    async fn ensure_session_allowed(
        &self,
        principal: &OperatorPrincipal,
        session_id: &VibexSessionId,
    ) -> VibexResult<AgentSession> {
        let session = self.port.get_session(session_id.clone()).await?;
        check_session_allowed(principal, &session)?;
        Ok(session)
    }

    async fn ensure_workspace_id_allowed(
        &self,
        principal: &OperatorPrincipal,
        workspace_id: &WorkspaceId,
    ) -> VibexResult<()> {
        if principal.workspace_allowlist.is_empty() {
            return Ok(());
        }
        let ws = self.port.get_workspace(workspace_id.clone()).await?;
        check_workspace_allowed(principal, &ws.root_path)
    }

    async fn ensure_optional_workspace_id_allowed(
        &self,
        principal: &OperatorPrincipal,
        workspace_id: Option<&WorkspaceId>,
    ) -> VibexResult<()> {
        match workspace_id {
            Some(ws_id) => self.ensure_workspace_id_allowed(principal, ws_id).await,
            None if principal.workspace_allowlist.is_empty() => Ok(()),
            None => Err(VibexError::permission(
                "operator_workspace_required",
                "workspaceId is required when principal has a workspace allowlist",
            )),
        }
    }

    async fn ensure_graph_allowed(
        &self,
        principal: &OperatorPrincipal,
        graph_id: &vibex_core::AutomationGraphId,
    ) -> VibexResult<AutomationGraph> {
        let graph = self.port.get_automation_graph(graph_id.clone()).await?;
        check_graph_allowed(principal, &graph)?;
        Ok(graph)
    }

    async fn ensure_scheduled_task_allowed(
        &self,
        principal: &OperatorPrincipal,
        task_id: &vibex_core::ScheduledTaskId,
    ) -> VibexResult<ScheduledTask> {
        let task = self.port.get_scheduled_task(task_id.clone()).await?;
        check_scheduled_task_allowed(principal, &task)?;
        Ok(task)
    }

    async fn dispatch_tool(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;

        match tool_name {
            LIST_SESSIONS
            | GET_SESSION
            | FETCH_TIMELINE
            | READ_TIMELINE_ATTACHMENT
            | CREATE_SESSION
            | SEND_MESSAGE
            | LIST_MESSAGE_QUEUE
            | MANAGE_MESSAGE_QUEUE
            | LIST_SCHEDULED_MESSAGES
            | CREATE_SCHEDULED_MESSAGE
            | MANAGE_SCHEDULED_MESSAGE
            | CONTINUE_TURN
            | INTERRUPT
            | FORK_SESSION
            | RENAME_SESSION
            | ARCHIVE_SESSION
            | UNARCHIVE_SESSION
            | DELETE_SESSION
            | GET_SIDEBAR_ORGANIZATION
            | PIN_SESSION
            | CREATE_FOLDER
            | RENAME_FOLDER
            | DELETE_FOLDER
            | MOVE_SIDEBAR_ITEMS
            | LIST_RUNTIME_OPTIONS
            | SET_RUNTIME
            | POLL_EVENTS
            | GET_USAGE => Box::pin(self.dispatch_tool_group_1(ctx, tool_name, args)).await,
            DELEGATE_SESSION
            | GET_TEAM_SNAPSHOT
            | GET_SESSION_TREE
            | CONTROL_TEAM_TASK
            | CONTROL_GOAL
            | ACKNOWLEDGE_TEAM_EVENTS
            | LIST_PENDING_APPROVALS
            | RESOLVE_PERMISSION
            | RESOLVE_ELICITATION
            | LIST_WORKSPACES
            | LIST_FILES
            | READ_FILE
            | SEARCH_FILES
            | WRITE_FILE
            | CREATE_DIRECTORY
            | RENAME_PATH
            | DELETE_PATH
            | GIT_STATUS
            | GIT_DIFF
            | GIT_LOG
            | GIT_COMMIT_DETAIL
            | GIT_BLAME
            | GIT_LIST_BRANCHES
            | GIT_STAGE
            | GIT_UNSTAGE
            | GIT_DISCARD
            | GIT_COMMIT
            | GIT_BRANCH_CREATE => Box::pin(self.dispatch_tool_group_2(ctx, tool_name, args)).await,
            GIT_BRANCH_CHECKOUT
            | GIT_REMOTE_ACTION
            | GIT_MERGE
            | GIT_REBASE
            | GIT_STASH
            | FORGE_LIST_PRS
            | FORGE_GET_PR
            | FORGE_LIST_ISSUES
            | FORGE_GET_ISSUE
            | FORGE_LIST_CI_RUNS
            | FORGE_GET_FAILED_LOG
            | FORGE_POST_COMMENT
            | FORGE_CREATE_PR
            | FORGE_GET_STATUS
            | FORGE_GET_PR_DIFF
            | FORGE_STAGE_REVIEW_DRAFT
            | FORGE_LINK_SESSION
            | FORGE_SUBMIT_REVIEW
            | FORGE_CREATE_ISSUE
            | FORGE_RERUN_CI
            | FORGE_MERGE_PR
            | FORGE_CLOSE_PR
            | LIST_AUTOMATIONS
            | CREATE_AUTOMATION
            | UPDATE_AUTOMATION
            | PAUSE_AUTOMATION
            | RESUME_AUTOMATION
            | ARCHIVE_AUTOMATION => {
                Box::pin(self.dispatch_tool_group_3(ctx, tool_name, args)).await
            }
            RUN_AUTOMATION
            | LIST_AUTOMATION_RUNS
            | CANCEL_AUTOMATION_RUN
            | LIST_SCHEDULED_TASKS
            | CREATE_SCHEDULED_TASK
            | UPDATE_SCHEDULED_TASK
            | SET_SCHEDULED_TASK_STATUS
            | DELETE_SCHEDULED_TASK
            | LIST_SCHEDULED_TASK_RUNS
            | LIST_PROVIDERS
            | CREATE_MODEL_PROVIDER
            | UPDATE_MODEL_PROVIDER
            | DELETE_MODEL_PROVIDER
            | MUTATE_PROVIDER_SECRET
            | TEST_MODEL_PROVIDER
            | FETCH_MODEL_PROVIDER_MODELS
            | BIND_MODEL_PROVIDER
            | CREATE_PROVIDER_PROFILE
            | UPDATE_PROVIDER_PROFILE
            | DELETE_PROVIDER_PROFILE
            | CREATE_MODEL_ROUTE
            | UPDATE_MODEL_ROUTE
            | DELETE_MODEL_ROUTE
            | BIND_MODEL_ROUTE
            | SET_AGENT_MODEL_SOURCE_DEFAULT
            | LIST_AGENTS
            | CREATE_CUSTOM_AGENT
            | DELETE_CUSTOM_AGENT => {
                Box::pin(self.dispatch_tool_group_4(ctx, tool_name, args)).await
            }
            UPDATE_AGENT_CONFIG
            | MANAGE_AGENT_INSTALL
            | AGENT_AUTH_STATUS
            | AGENT_AUTH_LOGIN
            | AGENT_AUTH_ACTION
            | OPERATOR_STATUS
            | OPERATOR_UPDATE_CONFIG
            | OPERATOR_LIST_PRINCIPALS
            | OPERATOR_GET_PRINCIPAL
            | OPERATOR_ISSUE_TOKEN
            | OPERATOR_UPDATE_PRINCIPAL
            | OPERATOR_REVEAL_TOKEN
            | OPERATOR_ROTATE_TOKEN
            | OPERATOR_REVOKE_PRINCIPAL
            | OPERATOR_DELETE_PRINCIPAL
            | OPERATOR_LIST_AUDIT
            | LIST_REMOTE_INSTANCES
            | MANAGE_REMOTE_INSTANCE
            | MANAGE_SSH_CONNECTION
            | MANAGE_WSL_CONNECTION
            | CLONE_SESSIONS
            | EXPORT_SESSION_CLONE_BUNDLE
            | IMPORT_SESSION_CLONE_BUNDLE
            | TRANSFER_SESSION_CLONE_ARTIFACT
            | LIST_TERMINALS
            | READ_TERMINAL_OUTPUT
            | CREATE_TERMINAL
            | SEND_TERMINAL_INPUT => {
                Box::pin(self.dispatch_tool_group_5(ctx, tool_name, args)).await
            }
            RESIZE_TERMINAL
            | CLOSE_TERMINAL
            | RESTART_TERMINAL
            | LIST_IM_CHANNELS
            | CREATE_IM_CHANNEL
            | UPDATE_IM_CHANNEL
            | DELETE_IM_CHANNEL
            | TEST_IM_CHANNEL
            | MANAGE_IM_PAIRING
            | REMOTE_PAIRING_STATUS
            | MANAGE_REMOTE_PAIRING
            | LIST_PAIRED_DEVICES
            | MANAGE_PAIRED_DEVICE
            | LIST_WORKTREES
            | WORKTREE_SNAPSHOT
            | CREATE_WORKTREE
            | MANAGE_WORKTREE
            | OPEN_PROJECT
            | DELETE_PROJECT
            | LIST_RESOURCES
            | MANAGE_MCP_SERVER
            | MANAGE_SKILL
            | MANAGE_PROMPT
            | GET_AGENT_QUOTAS
            | MANAGE_APP_UPDATE
            | GET_PREFERENCES
            | UPDATE_PREFERENCES
            | EXPORT_DIAGNOSTICS => {
                Box::pin(self.dispatch_tool_group_6(ctx, tool_name, args)).await
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    #[inline(never)]
    async fn dispatch_tool_group_1(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;
        let p = &ctx.principal;

        match tool_name {
            LIST_SESSIONS => {
                let req: OperatorListSessionsRequest = parse_args(args)?;
                if let Some(limit) = req.timeline_limit
                    && limit > 500
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "timelineLimit must be <= 500",
                    ));
                }
                let sessions = self
                    .port
                    .list_sessions(req.include_archived, req.timeline_limit)
                    .await?;
                let filtered: Vec<AgentSession> = sessions
                    .into_iter()
                    .filter(|s| check_session_allowed(p, s).is_ok())
                    .collect();
                to_json(filtered)
            }
            GET_SESSION => {
                let req: OperatorSessionRefRequest = parse_args(args)?;
                let session = self.ensure_session_allowed(p, &req.session_id).await?;
                to_json(session)
            }
            FETCH_TIMELINE => {
                let req: OperatorFetchTimelineToolRequest = parse_args(args)?;
                if req.fetch.limit == 0 || req.fetch.limit > 500 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "fetch.limit must be between 1 and 500",
                    ));
                }
                if req.fetch.max_turns == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "fetch.maxTurns must be >= 1",
                    ));
                }
                if req.fetch.max_bytes == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "fetch.maxBytes must be >= 1",
                    ));
                }
                self.ensure_session_allowed(p, &req.fetch.session_id)
                    .await?;
                let mut page = self.port.fetch_timeline(req.fetch).await?;
                if req.inline_attachments {
                    inline_page_attachments(&mut page).await;
                }
                to_json(page)
            }
            READ_TIMELINE_ATTACHMENT => {
                let req: OperatorReadTimelineAttachmentToolRequest = parse_args(args)?;
                if req.sequence < 1 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "sequence must be >= 1",
                    ));
                }
                if let Some(max_bytes) = req.max_bytes
                    && (max_bytes == 0 || max_bytes > HARD_ATTACHMENT_MAX_BYTES)
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        format!("maxBytes must be between 1 and {HARD_ATTACHMENT_MAX_BYTES}"),
                    ));
                }
                self.ensure_session_allowed(p, &req.session_id).await?;
                let sequence_i64 = i64::try_from(req.sequence).map_err(|_| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "timeline sequence exceeds supported i64 range",
                    )
                })?;
                let item = self
                    .port
                    .fetch_timeline_item(FetchTimelineItemRequest {
                        session_id: req.session_id.clone(),
                        sequence: sequence_i64,
                        include_full_detail: false,
                    })
                    .await?;
                let content = read_timeline_attachment_content(&item, &req).await?;
                to_json(content)
            }
            CREATE_SESSION => {
                let req: OperatorCreateSessionToolRequest = parse_args(args)?;
                check_workspace_allowed(p, &req.create.workspace_root)?;
                check_agent_allowed(p, req.create.runtime.agent_id.as_str())?;
                for mention in &req.mentions {
                    self.ensure_mention_allowed(p, mention).await?;
                }
                let created = self
                    .port
                    .create_session(
                        ctx,
                        req.create,
                        req.initial_prompt,
                        req.mentions,
                        req.wait_ms,
                    )
                    .await?;
                to_json(created)
            }
            SEND_MESSAGE => {
                let req: OperatorSendMessageToolRequest = parse_args(args)?;
                let sid = req.target_session_id().cloned().ok_or_else(|| {
                    VibexError::validation(
                        "operator_invalid_arguments",
                        "sessionId (or send.sessionId) is required",
                    )
                })?;
                self.ensure_session_allowed(p, &sid).await?;
                if let Some(ref rt) = req.desired_runtime {
                    check_agent_allowed(p, rt.agent_id.as_str())?;
                }
                if let Some(ref inner) = req.send {
                    check_agent_allowed(p, inner.desired_runtime.agent_id.as_str())?;
                }
                for mention in &req.mentions {
                    self.ensure_mention_allowed(p, mention).await?;
                }
                let resp = self.port.send_message(ctx, req).await?;
                if resp.disposition == OperatorMessageDeliveryDisposition::Queued {
                    let _ = self.emit_event(
                        OperatorEventKind::MessageQueueChanged,
                        Some(sid),
                        Some(resp.session.workspace_root.clone()),
                        Some(resp.session.agent_id.as_str().to_string()),
                        serde_json::json!({
                            "action": "enqueued",
                            "messageId": resp.queued_message_id,
                            "queuePosition": resp.queue_position,
                            "deliveryKind": OperatorQueuedMessageDeliveryKind::AfterTurn,
                        }),
                    );
                }
                to_json(resp)
            }
            LIST_MESSAGE_QUEUE => {
                let req: OperatorListMessageQueueRequest = parse_args(args)?;
                let snapshot = self.port.sidebar_organization().await?;
                if let Some(sid) = req.session_id {
                    self.ensure_session_allowed(p, &sid).await?;
                    let state = build_session_message_queue_state(&snapshot, &sid);
                    let items = state.items.clone();
                    return to_json(OperatorListMessageQueueResponse {
                        revision: snapshot.revision,
                        sessions: vec![state],
                        items,
                    });
                }
                let all_sessions = self.port.list_sessions(true, None).await?;
                let allowed_ids: HashSet<&str> = all_sessions
                    .iter()
                    .filter(|s| check_session_allowed(p, s).is_ok())
                    .map(|s| s.id.as_str())
                    .collect();
                let mut ordered_session_ids: Vec<VibexSessionId> = Vec::new();
                let mut seen: HashSet<String> = HashSet::new();
                for sid_str in snapshot
                    .queued_sends
                    .iter()
                    .map(|entry| entry.session_id.as_str())
                    .chain(snapshot.paused_queue_session_ids.iter().map(String::as_str))
                    .chain(snapshot.manual_queue_session_ids.iter().map(String::as_str))
                {
                    if allowed_ids.contains(sid_str)
                        && seen.insert(sid_str.to_string())
                        && let Ok(sid) = VibexSessionId::parse(sid_str)
                    {
                        ordered_session_ids.push(sid);
                    }
                }
                let mut sessions = Vec::with_capacity(ordered_session_ids.len());
                let mut items = Vec::new();
                for sid in ordered_session_ids {
                    let state = build_session_message_queue_state(&snapshot, &sid);
                    items.extend(state.items.iter().cloned());
                    sessions.push(state);
                }
                to_json(OperatorListMessageQueueResponse {
                    revision: snapshot.revision,
                    sessions,
                    items,
                })
            }
            MANAGE_MESSAGE_QUEUE => {
                let req: OperatorManageMessageQueueRequest = parse_args(args)?;
                let session = self.ensure_session_allowed(p, &req.session_id).await?;
                for mention in &req.mentions {
                    self.ensure_mention_allowed(p, mention).await?;
                }
                let sid_str = req.session_id.as_str().to_string();
                let (snapshot, removed_count) = match req.action {
                    OperatorMessageQueueAction::Remove => {
                        let message_id = req.message_id.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "messageId is required for action `remove`",
                            )
                        })?;
                        let before = self.port.sidebar_organization().await?;
                        let existed = before.queued_sends.iter().any(|entry| {
                            entry.session_id == sid_str && entry.message_id == message_id
                        });
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                                    session_id: sid_str,
                                    message_id,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, usize::from(existed))
                    }
                    OperatorMessageQueueAction::Clear => {
                        let current = self.port.sidebar_organization().await?;
                        let ids: Vec<u64> = current
                            .queued_sends
                            .iter()
                            .filter(|entry| entry.session_id == sid_str)
                            .map(|entry| entry.message_id)
                            .collect();
                        if ids.is_empty() {
                            if let Some(expected) = req.expected_revision
                                && current.revision != expected
                            {
                                return Err(VibexError::conflict(
                                    "remote_sidebar_organization_stale_revision",
                                    "stale sidebar revision",
                                ));
                            }
                            (current, 0)
                        } else {
                            let removed = ids.len();
                            let mut latest = current;
                            for (index, message_id) in ids.into_iter().enumerate() {
                                let expected = if index == 0 {
                                    req.expected_revision
                                } else {
                                    None
                                };
                                latest = self
                                    .port
                                    .mutate_sidebar_organization(
                                        ctx,
                                        RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                                            session_id: sid_str.clone(),
                                            message_id,
                                        },
                                        expected,
                                    )
                                    .await?;
                            }
                            (latest, removed)
                        }
                    }
                    OperatorMessageQueueAction::Edit => {
                        let message_id = req.message_id.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "messageId is required for action `edit`",
                            )
                        })?;
                        let text = req.text.unwrap_or_default();
                        if text.trim().is_empty() && req.attachments.is_empty() {
                            return Err(VibexError::validation(
                                "empty_agent_message",
                                "text or attachments must not be empty for action `edit`",
                            ));
                        }
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SetQueuedSend {
                                    session_id: sid_str,
                                    message_id,
                                    text,
                                    attachments: req.attachments,
                                    mentions: req.mentions,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, 0)
                    }
                    OperatorMessageQueueAction::Move => {
                        let message_id = req.message_id.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "messageId is required for action `move`",
                            )
                        })?;
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::MoveQueuedSend {
                                    session_id: sid_str,
                                    message_id,
                                    before_message_id: req.before_message_id,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, 0)
                    }
                    OperatorMessageQueueAction::SendNow => {
                        let message_id = req.message_id.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "messageId is required for action `send_now`",
                            )
                        })?;
                        let before = self.port.sidebar_organization().await?;
                        let exists = before.queued_sends.iter().any(|entry| {
                            entry.session_id == sid_str && entry.message_id == message_id
                        });
                        if !exists {
                            return Err(VibexError::validation(
                                "queued_message_not_found",
                                format!("queued message `{message_id}` was not found on session"),
                            ));
                        }
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SendQueuedSendNow {
                                    session_id: sid_str,
                                    message_id,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, 0)
                    }
                    OperatorMessageQueueAction::SetPaused => {
                        let paused = req.paused.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "paused is required for action `set_paused`",
                            )
                        })?;
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SetQueuePaused {
                                    session_id: sid_str,
                                    paused,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, 0)
                    }
                    OperatorMessageQueueAction::SetManual => {
                        let manual = req.manual.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "manual is required for action `set_manual`",
                            )
                        })?;
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SetQueueManual {
                                    session_id: sid_str,
                                    manual,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, 0)
                    }
                };
                let queue = build_session_message_queue_state(&snapshot, &req.session_id);
                let _ = self.emit_event(
                    OperatorEventKind::MessageQueueChanged,
                    Some(req.session_id.clone()),
                    Some(session.workspace_root),
                    Some(session.agent_id.as_str().to_string()),
                    serde_json::json!({
                        "action": req.action.as_str(),
                        "messageId": req.message_id,
                        "beforeMessageId": req.before_message_id,
                        "removedCount": removed_count,
                        "queueLength": queue.items.len(),
                        "paused": queue.paused,
                        "manualMode": queue.manual_mode,
                        "revision": snapshot.revision,
                    }),
                );
                to_json(OperatorManageMessageQueueResponse {
                    action: req.action,
                    revision: snapshot.revision,
                    removed_count,
                    queue,
                })
            }
            LIST_SCHEDULED_MESSAGES => {
                let req: OperatorListScheduledMessagesRequest = parse_args(args)?;
                let snapshot = self.port.sidebar_organization().await?;
                if let Some(sid) = req.session_id {
                    self.ensure_session_allowed(p, &sid).await?;
                    let items = build_session_scheduled_messages(&snapshot, &sid);
                    return to_json(OperatorListScheduledMessagesResponse {
                        revision: snapshot.revision,
                        items,
                    });
                }
                let all_sessions = self.port.list_sessions(true, None).await?;
                let allowed_ids: HashSet<&str> = all_sessions
                    .iter()
                    .filter(|s| check_session_allowed(p, s).is_ok())
                    .map(|s| s.id.as_str())
                    .collect();
                let mut ordered_session_ids: Vec<VibexSessionId> = Vec::new();
                let mut seen: HashSet<String> = HashSet::new();
                for entry in &snapshot.queued_sends {
                    if entry.scheduled_at_ms.is_some()
                        && allowed_ids.contains(entry.session_id.as_str())
                        && seen.insert(entry.session_id.clone())
                        && let Ok(sid) = VibexSessionId::parse(&entry.session_id)
                    {
                        ordered_session_ids.push(sid);
                    }
                }
                let mut items = Vec::new();
                for sid in ordered_session_ids {
                    items.extend(build_session_scheduled_messages(&snapshot, &sid));
                }
                items.sort_by_key(|item| (item.scheduled_at_ms, item.message_id));
                to_json(OperatorListScheduledMessagesResponse {
                    revision: snapshot.revision,
                    items,
                })
            }
            CREATE_SCHEDULED_MESSAGE => {
                let req: OperatorCreateScheduledMessageRequest = parse_args(args)?;
                let session = self.ensure_session_allowed(p, &req.session_id).await?;
                for mention in &req.mentions {
                    self.ensure_mention_allowed(p, mention).await?;
                }
                if req.text.trim().is_empty() && req.attachments.is_empty() {
                    return Err(VibexError::validation(
                        "empty_agent_message",
                        "text or attachments must not be empty",
                    ));
                }
                let now_ms = unix_timestamp_ms();
                if req.scheduled_at_ms <= now_ms {
                    return Err(VibexError::validation(
                        "invalid_scheduled_time",
                        "scheduledAtMs must be a future Unix epoch timestamp in milliseconds",
                    ));
                }
                let desired_runtime = match (req.desired_runtime, req.reasoning_effort) {
                    (Some(mut rt), Some(effort)) => {
                        check_agent_allowed(p, rt.agent_id.as_str())?;
                        rt.reasoning_effort = Some(effort);
                        Some(rt)
                    }
                    (Some(rt), None) => {
                        check_agent_allowed(p, rt.agent_id.as_str())?;
                        Some(rt)
                    }
                    (None, Some(effort)) => {
                        let opts = self
                            .port
                            .list_runtime_options(Some(req.session_id.clone()))
                            .await
                            .map_err(|_| {
                                VibexError::validation(
                                    "desired_runtime_required",
                                    "desiredRuntime is required when reasoningEffort is set and session runtime options are unavailable",
                                )
                            })?;
                        let mut rt = opts
                            .session_selection
                            .map(|state| state.desired)
                            .ok_or_else(|| {
                                VibexError::validation(
                                    "desired_runtime_required",
                                    "desiredRuntime is required when reasoningEffort is set on a session without an active runtime selection",
                                )
                            })?;
                        check_agent_allowed(p, rt.agent_id.as_str())?;
                        rt.reasoning_effort = Some(effort);
                        Some(rt)
                    }
                    (None, None) => None,
                };
                let sid_str = req.session_id.as_str().to_string();
                let before = self.port.sidebar_organization().await?;
                let existing_ids: HashSet<u64> = before
                    .queued_sends
                    .iter()
                    .filter(|entry| entry.session_id == sid_str)
                    .map(|entry| entry.message_id)
                    .collect();
                let snapshot = self
                    .port
                    .mutate_sidebar_organization(
                        ctx,
                        RemoteSidebarOrganizationMutation::EnqueueScheduledSend {
                            session_id: sid_str,
                            text: req.text,
                            attachments: req.attachments,
                            mentions: req.mentions,
                            scheduled_at_ms: req.scheduled_at_ms,
                            desired_runtime,
                        },
                        req.expected_revision,
                    )
                    .await?;
                let session_scheduled =
                    build_session_scheduled_messages(&snapshot, &req.session_id);
                let message = session_scheduled
                    .iter()
                    .rev()
                    .find(|item| !existing_ids.contains(&item.message_id))
                    .or_else(|| {
                        session_scheduled
                            .iter()
                            .rev()
                            .find(|item| item.scheduled_at_ms == req.scheduled_at_ms)
                    })
                    .cloned()
                    .ok_or_else(|| {
                        VibexError::conflict(
                            "scheduled_message_not_recorded",
                            "scheduled message was not present in the resulting session queue snapshot",
                        )
                    })?;
                let _ = self.emit_event(
                    OperatorEventKind::MessageQueueChanged,
                    Some(req.session_id.clone()),
                    Some(session.workspace_root),
                    Some(session.agent_id.as_str().to_string()),
                    serde_json::json!({
                        "action": "scheduled",
                        "messageId": message.message_id,
                        "queuePosition": message.queue_position,
                        "deliveryKind": OperatorQueuedMessageDeliveryKind::Scheduled,
                        "scheduledAtMs": message.scheduled_at_ms,
                        "revision": snapshot.revision,
                    }),
                );
                to_json(OperatorCreateScheduledMessageResponse {
                    revision: snapshot.revision,
                    message,
                })
            }
            MANAGE_SCHEDULED_MESSAGE => {
                let req: OperatorManageScheduledMessageRequest = parse_args(args)?;
                let session = self.ensure_session_allowed(p, &req.session_id).await?;
                for mention in &req.mentions {
                    self.ensure_mention_allowed(p, mention).await?;
                }
                let sid_str = req.session_id.as_str().to_string();
                let before = self.port.sidebar_organization().await?;
                let existing = before.queued_sends.iter().find(|entry| {
                    entry.session_id == sid_str && entry.message_id == req.message_id
                });
                match existing {
                    Some(entry) if entry.scheduled_at_ms.is_none() => {
                        return Err(VibexError::validation(
                            "message_not_scheduled",
                            format!(
                                "message `{}` is an unscheduled queued message; use `{MANAGE_MESSAGE_QUEUE}` instead",
                                req.message_id
                            ),
                        ));
                    }
                    None if req.action == OperatorScheduledMessageAction::Cancel => {
                        if let Some(expected) = req.expected_revision
                            && before.revision != expected
                        {
                            return Err(VibexError::conflict(
                                "remote_sidebar_organization_stale_revision",
                                "stale sidebar revision",
                            ));
                        }
                        return to_json(OperatorManageScheduledMessageResponse {
                            action: req.action,
                            revision: before.revision,
                            message: None,
                            cancelled: false,
                        });
                    }
                    None => {
                        return Err(VibexError::validation(
                            "scheduled_message_not_found",
                            format!(
                                "scheduled message `{}` was not found on session",
                                req.message_id
                            ),
                        ));
                    }
                    Some(_) => {}
                }
                let (snapshot, cancelled) = match req.action {
                    OperatorScheduledMessageAction::Reschedule => {
                        let scheduled_at_ms = req.scheduled_at_ms.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "scheduledAtMs is required for action `reschedule`",
                            )
                        })?;
                        if scheduled_at_ms <= unix_timestamp_ms() {
                            return Err(VibexError::validation(
                                "invalid_scheduled_time",
                                "scheduledAtMs must be a future Unix epoch timestamp in milliseconds",
                            ));
                        }
                        let mut snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SetScheduledSend {
                                    session_id: sid_str.clone(),
                                    message_id: req.message_id,
                                    scheduled_at_ms: Some(scheduled_at_ms),
                                },
                                req.expected_revision,
                            )
                            .await?;
                        let wants_content_update = req.text.is_some()
                            || !req.attachments.is_empty()
                            || !req.mentions.is_empty();
                        if wants_content_update {
                            let text = req.text.unwrap_or_default();
                            if text.trim().is_empty() && req.attachments.is_empty() {
                                return Err(VibexError::validation(
                                    "empty_agent_message",
                                    "text or attachments must not be empty when updating message content",
                                ));
                            }
                            snap = self
                                .port
                                .mutate_sidebar_organization(
                                    ctx,
                                    RemoteSidebarOrganizationMutation::SetQueuedSend {
                                        session_id: sid_str,
                                        message_id: req.message_id,
                                        text,
                                        attachments: req.attachments,
                                        mentions: req.mentions,
                                    },
                                    None,
                                )
                                .await?;
                        }
                        (snap, false)
                    }
                    OperatorScheduledMessageAction::Edit => {
                        let text = req.text.unwrap_or_default();
                        if text.trim().is_empty() && req.attachments.is_empty() {
                            return Err(VibexError::validation(
                                "empty_agent_message",
                                "text or attachments must not be empty for action `edit`",
                            ));
                        }
                        if let Some(scheduled_at_ms) = req.scheduled_at_ms
                            && scheduled_at_ms <= unix_timestamp_ms()
                        {
                            return Err(VibexError::validation(
                                "invalid_scheduled_time",
                                "scheduledAtMs must be a future Unix epoch timestamp in milliseconds",
                            ));
                        }
                        let mut snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SetQueuedSend {
                                    session_id: sid_str.clone(),
                                    message_id: req.message_id,
                                    text,
                                    attachments: req.attachments,
                                    mentions: req.mentions,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        if let Some(scheduled_at_ms) = req.scheduled_at_ms {
                            snap = self
                                .port
                                .mutate_sidebar_organization(
                                    ctx,
                                    RemoteSidebarOrganizationMutation::SetScheduledSend {
                                        session_id: sid_str,
                                        message_id: req.message_id,
                                        scheduled_at_ms: Some(scheduled_at_ms),
                                    },
                                    None,
                                )
                                .await?;
                        }
                        (snap, false)
                    }
                    OperatorScheduledMessageAction::Cancel => {
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::RemoveQueuedSend {
                                    session_id: sid_str,
                                    message_id: req.message_id,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, true)
                    }
                    OperatorScheduledMessageAction::ClearSchedule => {
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SetScheduledSend {
                                    session_id: sid_str,
                                    message_id: req.message_id,
                                    scheduled_at_ms: None,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, false)
                    }
                    OperatorScheduledMessageAction::SendNow => {
                        let snap = self
                            .port
                            .mutate_sidebar_organization(
                                ctx,
                                RemoteSidebarOrganizationMutation::SendQueuedSendNow {
                                    session_id: sid_str,
                                    message_id: req.message_id,
                                },
                                req.expected_revision,
                            )
                            .await?;
                        (snap, false)
                    }
                };
                let message = find_scheduled_message(&snapshot, &req.session_id, req.message_id);
                let _ = self.emit_event(
                    OperatorEventKind::MessageQueueChanged,
                    Some(req.session_id.clone()),
                    Some(session.workspace_root),
                    Some(session.agent_id.as_str().to_string()),
                    serde_json::json!({
                        "action": format!("scheduled_{}", req.action.as_str()),
                        "messageId": req.message_id,
                        "scheduledAtMs": message.as_ref().map(|item| item.scheduled_at_ms),
                        "cancelled": cancelled,
                        "revision": snapshot.revision,
                    }),
                );
                to_json(OperatorManageScheduledMessageResponse {
                    action: req.action,
                    revision: snapshot.revision,
                    message,
                    cancelled,
                })
            }
            CONTINUE_TURN => {
                let req: OperatorContinueTurnToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.continue_turn.session_id)
                    .await?;
                let items = self.port.continue_turn(ctx, req.continue_turn).await?;
                to_json(items)
            }
            INTERRUPT => {
                let req: OperatorSessionRefRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.session_id).await?;
                let session = self.port.interrupt_session(ctx, req.session_id).await?;
                to_json(session)
            }
            FORK_SESSION => {
                let req: OperatorForkSessionToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.fork.source_session_id)
                    .await?;
                let forked = self.port.fork_session(ctx, req.fork).await?;
                to_json(forked)
            }
            RENAME_SESSION => {
                let req: OperatorRenameSessionToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.rename.session_id)
                    .await?;
                let renamed = self.port.rename_session(ctx, req.rename).await?;
                to_json(renamed)
            }
            ARCHIVE_SESSION => {
                let req: OperatorSessionRefRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.session_id).await?;
                let updated = self
                    .port
                    .set_session_archived(ctx, req.session_id, true)
                    .await?;
                to_json(updated)
            }
            UNARCHIVE_SESSION => {
                let req: OperatorSessionRefRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.session_id).await?;
                let updated = self
                    .port
                    .set_session_archived(ctx, req.session_id, false)
                    .await?;
                to_json(updated)
            }
            DELETE_SESSION => {
                let req: OperatorSessionRefRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.session_id).await?;
                self.port
                    .delete_session(ctx, req.session_id.clone())
                    .await?;
                to_json(serde_json::json!({ "deleted": true, "sessionId": req.session_id }))
            }
            GET_SIDEBAR_ORGANIZATION => {
                let _: OperatorEmptyRequest = parse_args(args)?;
                let snapshot = self.port.sidebar_organization().await?;
                let filtered = self.filter_sidebar_organization(p, snapshot).await?;
                to_json(filtered)
            }
            PIN_SESSION => {
                let req: OperatorPinSessionToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.session_id).await?;
                let snapshot = self
                    .port
                    .mutate_sidebar_organization(
                        ctx,
                        RemoteSidebarOrganizationMutation::SetSessionPinned {
                            session_id: req.session_id.to_string(),
                            pinned: req.pinned,
                        },
                        req.expected_revision,
                    )
                    .await?;
                let filtered = self.filter_sidebar_organization(p, snapshot).await?;
                to_json(filtered)
            }
            CREATE_FOLDER => {
                let req: OperatorCreateFolderToolRequest = parse_args(args)?;
                let name = req.name.trim();
                if name.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "folder name must not be empty",
                    ));
                }
                if let Some(ref ws_id) = req.workspace_id
                    && let Ok(parsed_ws) = WorkspaceId::parse(ws_id.clone())
                {
                    self.ensure_workspace_id_allowed(p, &parsed_ws).await?;
                }
                let snapshot = self
                    .port
                    .mutate_sidebar_organization(
                        ctx,
                        RemoteSidebarOrganizationMutation::CreateFolder {
                            name: name.to_string(),
                            project_id: req.project_id,
                            workspace_id: req.workspace_id,
                            parent_folder_id: req.parent_folder_id,
                        },
                        req.expected_revision,
                    )
                    .await?;
                let filtered = self.filter_sidebar_organization(p, snapshot).await?;
                to_json(filtered)
            }
            RENAME_FOLDER => {
                let req: OperatorRenameFolderToolRequest = parse_args(args)?;
                let folder_id = req.folder_id.trim();
                let name = req.name.trim();
                if folder_id.is_empty() || name.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "folderId and name must not be empty",
                    ));
                }
                self.ensure_sidebar_folder_allowed(p, folder_id).await?;
                let snapshot = self
                    .port
                    .mutate_sidebar_organization(
                        ctx,
                        RemoteSidebarOrganizationMutation::RenameFolder {
                            folder_id: folder_id.to_string(),
                            name: name.to_string(),
                        },
                        req.expected_revision,
                    )
                    .await?;
                let filtered = self.filter_sidebar_organization(p, snapshot).await?;
                to_json(filtered)
            }
            DELETE_FOLDER => {
                let req: OperatorDeleteFolderToolRequest = parse_args(args)?;
                let folder_id = req.folder_id.trim();
                if folder_id.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "folderId must not be empty",
                    ));
                }
                self.ensure_sidebar_folder_allowed(p, folder_id).await?;
                let snapshot = self
                    .port
                    .mutate_sidebar_organization(
                        ctx,
                        RemoteSidebarOrganizationMutation::DeleteFolder {
                            folder_id: folder_id.to_string(),
                        },
                        req.expected_revision,
                    )
                    .await?;
                let filtered = self.filter_sidebar_organization(p, snapshot).await?;
                to_json(filtered)
            }
            MOVE_SIDEBAR_ITEMS => {
                let req: OperatorMoveSidebarItemsToolRequest = parse_args(args)?;
                if req.items.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "items must not be empty",
                    ));
                }
                for item in req.items.iter().chain(req.anchor.iter()) {
                    if item.kind == RemoteSidebarItemKind::Session
                        && let Ok(sid) = VibexSessionId::parse(item.id.clone())
                    {
                        self.ensure_session_allowed(p, &sid).await?;
                    } else if item.kind == RemoteSidebarItemKind::Folder {
                        self.ensure_sidebar_folder_allowed(p, &item.id).await?;
                    }
                }
                let snapshot = self
                    .port
                    .mutate_sidebar_organization(
                        ctx,
                        RemoteSidebarOrganizationMutation::MoveItems {
                            items: req.items,
                            anchor: req.anchor,
                            position: req.position,
                            project_id: req.project_id,
                        },
                        req.expected_revision,
                    )
                    .await?;
                let filtered = self.filter_sidebar_organization(p, snapshot).await?;
                to_json(filtered)
            }
            LIST_RUNTIME_OPTIONS => {
                let req: OperatorListRuntimeOptionsRequest = parse_args(args)?;
                if let Some(ref sid) = req.session_id {
                    self.ensure_session_allowed(p, sid).await?;
                }
                let mut resp = self.port.list_runtime_options(req.session_id).await?;
                if !p.agent_allowlist.is_empty() {
                    resp.catalog
                        .agents
                        .retain(|a| p.allows_agent(a.agent_id.as_str()));
                    resp.catalog
                        .auth_sources
                        .retain(|s| p.allows_agent(s.agent_id.as_str()));
                    resp.catalog
                        .options
                        .retain(|o| p.allows_agent(o.selection.agent_id.as_str()));
                }
                to_json(resp)
            }
            SET_RUNTIME => {
                let req: OperatorSetRuntimeToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.session_id).await?;
                check_agent_allowed(p, req.desired.agent_id.as_str())?;
                let rt_req = req.into_runtime_request(ctx.effective_idempotency_key());
                let state = self.port.set_desired_runtime(ctx, rt_req).await?;
                to_json(state)
            }
            POLL_EVENTS => {
                let req: OperatorPollEventsRequest = parse_args(args)?;
                if let Some(limit) = req.limit
                    && (limit == 0 || limit > 500)
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "limit must be between 1 and 500",
                    ));
                }
                let page = self.db.poll_events(p, &req)?;
                to_json(page)
            }
            GET_USAGE => {
                let req: OperatorGetUsageRequest = parse_args(args)?;
                if let Some(ref sid) = req.session_id {
                    self.ensure_session_allowed(p, sid).await?;
                }
                let raw_stat_req = match req.statistics {
                    Some(stat_req) => Some(stat_req),
                    None if req.session_id.is_none() => {
                        Some(vibex_core::AgentUsageStatisticsRequest::default())
                    }
                    None => None,
                };
                let statistics = match raw_stat_req {
                    Some(mut stat_req) => {
                        for agent_id in &stat_req.agent_ids {
                            check_agent_allowed(p, agent_id.as_str())?;
                        }
                        for sid in &stat_req.session_ids {
                            self.ensure_session_allowed(p, sid).await?;
                        }
                        if !p.agent_allowlist.is_empty() && stat_req.agent_ids.is_empty() {
                            for allowed_agent in &p.agent_allowlist {
                                if let Ok(aid) = vibex_core::AgentId::parse(allowed_agent.clone()) {
                                    stat_req.agent_ids.push(aid);
                                }
                            }
                        }
                        if !p.workspace_allowlist.is_empty() && stat_req.session_ids.is_empty() {
                            let sessions = self.port.list_sessions(true, None).await?;
                            let allowed_sids: Vec<VibexSessionId> = sessions
                                .into_iter()
                                .filter(|s| check_session_allowed(p, s).is_ok())
                                .map(|s| s.id)
                                .collect();
                            if allowed_sids.is_empty() {
                                None
                            } else {
                                stat_req.session_ids = allowed_sids;
                                Some(self.port.usage_statistics(stat_req).await?)
                            }
                        } else {
                            Some(self.port.usage_statistics(stat_req).await?)
                        }
                    }
                    None => None,
                };
                let session_token_usage = match req.session_id {
                    Some(sid) => self.port.session_token_usage(sid).await?,
                    None => None,
                };
                to_json(OperatorUsageResponse {
                    statistics,
                    session_token_usage,
                })
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    #[inline(never)]
    async fn dispatch_tool_group_2(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;
        let p = &ctx.principal;

        match tool_name {
            DELEGATE_SESSION => {
                let req: OperatorDelegateToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.delegate.parent_session_id)
                    .await?;
                if let Some(ref existing_sid) = req.delegate.existing_session_id {
                    self.ensure_session_allowed(p, existing_sid).await?;
                }
                for ctx_ref in &req.delegate.context_refs {
                    self.ensure_session_allowed(p, &ctx_ref.session_id).await?;
                }
                for mention in &req.delegate.mentions {
                    self.ensure_mention_allowed(p, mention).await?;
                }
                let result = self.port.delegate_session(ctx, req.delegate).await?;
                to_json(result)
            }
            GET_TEAM_SNAPSHOT => {
                let req: OperatorTeamSnapshotToolRequest = parse_args(args)?;
                if let Some(limit) = req.snapshot.limit
                    && (limit == 0 || limit > 100)
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "snapshot.limit must be between 1 and 100",
                    ));
                }
                self.ensure_session_allowed(p, &req.snapshot.session_id)
                    .await?;
                let snapshot = self.port.team_snapshot(ctx, req.snapshot).await?;
                to_json(snapshot)
            }
            GET_SESSION_TREE => {
                let req: OperatorSessionTreeToolRequest = parse_args(args)?;
                if let Some(limit) = req.tree.limit
                    && (limit == 0 || limit > 100)
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "tree.limit must be between 1 and 100",
                    ));
                }
                if let Some(ref parent) = req.tree.parent_session_id {
                    self.ensure_session_allowed(p, parent).await?;
                }
                let mut page = self.port.session_tree(ctx, req.tree).await?;
                if !p.workspace_allowlist.is_empty() || !p.agent_allowlist.is_empty() {
                    page.registry
                        .retain(|s| check_session_allowed(p, s).is_ok());
                    let allowed_ids: HashSet<&str> =
                        page.registry.iter().map(|s| s.id.as_str()).collect();
                    page.nodes
                        .retain(|n| allowed_ids.contains(n.session_ref.id.as_str()));
                    page.ancestors
                        .retain(|n| allowed_ids.contains(n.session_ref.id.as_str()));
                }
                to_json(page)
            }
            CONTROL_TEAM_TASK => {
                let req: OperatorControlTeamTaskToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.control.session_id)
                    .await?;
                let view = self.port.control_team_task(ctx, req.control).await?;
                to_json(view)
            }
            CONTROL_GOAL => {
                let req: OperatorControlGoalToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.goal.session_id).await?;
                let res = self.port.control_goal(ctx, req.goal).await?;
                to_json(res)
            }
            ACKNOWLEDGE_TEAM_EVENTS => {
                let req: OperatorAckTeamEventsToolRequest = parse_args(args)?;
                self.ensure_session_allowed(p, &req.ack.session_id).await?;
                let count = self.port.acknowledge_team_events(ctx, req.ack).await?;
                to_json(serde_json::json!({ "acknowledged": count }))
            }
            LIST_PENDING_APPROVALS => {
                let req: OperatorListPendingApprovalsRequest = parse_args(args)?;
                if let Some(ref sid) = req.session_id {
                    self.ensure_session_allowed(p, sid).await?;
                }
                let raw = self.port.list_pending_approvals(req.session_id).await?;
                let filtered = self.filter_pending_approvals(p, raw).await?;
                to_json(filtered)
            }
            RESOLVE_PERMISSION => {
                let req: OperatorResolvePermissionToolRequest = parse_args(args)?;
                let resolve_req = req.into_resolve_request(unix_timestamp_ms(), p)?;
                let session = self
                    .ensure_session_allowed(p, &resolve_req.session_id)
                    .await?;
                let perm = self
                    .port
                    .get_permission_request(resolve_req.request_id.clone())
                    .await?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "permission_request_not_found",
                            "permission request was not found",
                        )
                    })?;
                if perm.session_id != resolve_req.session_id {
                    return Err(VibexError::validation(
                        "permission_session_mismatch",
                        "permission request does not belong to the specified sessionId",
                    ));
                }
                evaluate_permission_policy(
                    p.approval_policy.as_ref(),
                    &perm,
                    resolve_req.resolution.response,
                    &session.workspace_root,
                    session.agent_id.as_str(),
                )?;
                let updated = self.port.resolve_permission(ctx, resolve_req).await?;
                to_json(updated)
            }
            RESOLVE_ELICITATION => {
                let req: OperatorResolveElicitationToolRequest = parse_args(args)?;
                let resolve_req = req.into_resolve_request(unix_timestamp_ms())?;
                self.ensure_session_allowed(p, &resolve_req.session_id)
                    .await?;
                let elicitation = self
                    .port
                    .get_elicitation_request(resolve_req.request_id.clone())
                    .await?
                    .ok_or_else(|| {
                        VibexError::validation(
                            "elicitation_request_not_found",
                            "elicitation request was not found",
                        )
                    })?;
                if elicitation.session_id != resolve_req.session_id {
                    return Err(VibexError::validation(
                        "elicitation_session_mismatch",
                        "elicitation request does not belong to the specified sessionId",
                    ));
                }
                evaluate_elicitation_policy(
                    p.approval_policy.as_ref(),
                    resolve_req.resolution.action,
                )?;
                let updated = self.port.resolve_elicitation(ctx, resolve_req).await?;
                to_json(updated)
            }
            LIST_WORKSPACES => {
                let _: OperatorEmptyRequest = parse_args(args)?;
                let workspaces = self.port.list_workspaces().await?;
                let filtered: Vec<_> = workspaces
                    .into_iter()
                    .filter(|w| p.allows_workspace(&w.root_path))
                    .collect();
                to_json(filtered)
            }
            LIST_FILES => {
                let req: OperatorListFilesToolRequest = parse_args(args)?;
                if req.tree.max_depth == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "tree.maxDepth must be >= 1",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.tree.workspace_id)
                    .await?;
                to_json(self.port.list_files(req.tree).await?)
            }
            READ_FILE => {
                let req: OperatorReadFileToolRequest = parse_args(args)?;
                if req.read.max_bytes == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "read.maxBytes must be >= 1",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.read.workspace_id)
                    .await?;
                to_json(self.port.read_file(req.read).await?)
            }
            SEARCH_FILES => {
                let req: OperatorSearchFilesToolRequest = parse_args(args)?;
                if req.search.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "search.limit must be >= 1",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.search.workspace_id)
                    .await?;
                to_json(self.port.search_files(req.search).await?)
            }
            WRITE_FILE => {
                let req: OperatorWriteFileToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.write.workspace_id)
                    .await?;
                to_json(self.port.write_file(ctx, req.write).await?)
            }
            CREATE_DIRECTORY => {
                let req: OperatorCreateDirectoryToolRequest = parse_args(args)?;
                if req.path.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "path must not be empty",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                let workspace_id = req.workspace_id.clone();
                let path = req.path.clone();
                self.port
                    .create_directory(ctx, req.into_mutation_request())
                    .await?;
                to_json(serde_json::json!({
                    "created": true,
                    "workspaceId": workspace_id,
                    "path": path
                }))
            }
            RENAME_PATH => {
                let req: OperatorRenamePathToolRequest = parse_args(args)?;
                if req.path.trim().is_empty() || req.new_path.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "path and newPath must not be empty",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                let workspace_id = req.workspace_id.clone();
                let path = req.path.clone();
                let new_path = req.new_path.clone();
                self.port
                    .rename_path(ctx, req.into_mutation_request())
                    .await?;
                to_json(serde_json::json!({
                    "renamed": true,
                    "workspaceId": workspace_id,
                    "path": path,
                    "newPath": new_path
                }))
            }
            DELETE_PATH => {
                let req: OperatorDeletePathToolRequest = parse_args(args)?;
                if req.path.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "path must not be empty",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                let workspace_id = req.workspace_id.clone();
                let path = req.path.clone();
                self.port
                    .delete_path(ctx, req.into_mutation_request())
                    .await?;
                to_json(serde_json::json!({
                    "deleted": true,
                    "workspaceId": workspace_id,
                    "path": path
                }))
            }
            GIT_STATUS => {
                let req: OperatorWorkspaceRefRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                to_json(self.port.git_status(req.workspace_id).await?)
            }
            GIT_DIFF => {
                let req: OperatorGitDiffToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.diff.workspace_id)
                    .await?;
                to_json(self.port.git_diff(req.diff).await?)
            }
            GIT_LOG => {
                let req: OperatorGitLogToolRequest = parse_args(args)?;
                if req.history.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "history.limit must be >= 1",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.history.workspace_id)
                    .await?;
                to_json(self.port.git_log(req.history).await?)
            }
            GIT_COMMIT_DETAIL => {
                let req: GitCommitDetailRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                to_json(self.port.git_commit_detail(req).await?)
            }
            GIT_BLAME => {
                let req: GitBlameRequest = parse_args(args)?;
                if req.start_line == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "startLine must be >= 1",
                    ));
                }
                if req.end_line == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "endLine must be >= 1",
                    ));
                }
                if let (Some(start), Some(end)) = (req.start_line, req.end_line)
                    && end < start
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "endLine must be >= startLine",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                to_json(self.port.git_blame(req).await?)
            }
            GIT_LIST_BRANCHES => {
                let req: OperatorWorkspaceRefRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                to_json(self.port.git_list_branches(req.workspace_id).await?)
            }
            GIT_STAGE => {
                let req: OperatorGitStageToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.stage.workspace_id)
                    .await?;
                to_json(self.port.git_stage(ctx, req.stage).await?)
            }
            GIT_UNSTAGE => {
                let req: OperatorGitStageToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.stage.workspace_id)
                    .await?;
                to_json(self.port.git_unstage(ctx, req.stage).await?)
            }
            GIT_DISCARD => {
                let req: OperatorGitStageToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.stage.workspace_id)
                    .await?;
                to_json(self.port.git_discard(ctx, req.stage).await?)
            }
            GIT_COMMIT => {
                let req: OperatorGitCommitToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.commit.workspace_id)
                    .await?;
                to_json(self.port.git_commit(ctx, req.commit).await?)
            }
            GIT_BRANCH_CREATE => {
                let req: OperatorGitBranchCreateToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.branch.workspace_id)
                    .await?;
                to_json(self.port.git_branch_create(ctx, req.branch).await?)
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    #[inline(never)]
    async fn dispatch_tool_group_3(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;
        let p = &ctx.principal;

        match tool_name {
            GIT_BRANCH_CHECKOUT => {
                let req: OperatorGitBranchCheckoutToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.branch.workspace_id)
                    .await?;
                to_json(self.port.git_branch_checkout(ctx, req.branch).await?)
            }
            GIT_REMOTE_ACTION => {
                let req: OperatorGitRemoteActionToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.remote_action.workspace_id)
                    .await?;
                to_json(self.port.git_remote_action(ctx, req.remote_action).await?)
            }
            GIT_MERGE => {
                let req: OperatorGitMergeToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.merge.workspace_id)
                    .await?;
                to_json(self.port.git_merge(ctx, req.merge).await?)
            }
            GIT_REBASE => {
                let req: OperatorGitRebaseToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.rebase.workspace_id)
                    .await?;
                to_json(self.port.git_rebase(ctx, req.rebase).await?)
            }
            GIT_STASH => {
                let req: OperatorGitStashToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.stash.workspace_id)
                    .await?;
                to_json(self.port.git_stash(ctx, req.stash).await?)
            }
            FORGE_LIST_PRS => {
                let query: vibex_core::ChangeRequestListQuery = parse_args(args)?;
                self.ensure_optional_workspace_id_allowed(p, query.workspace_id.as_ref())
                    .await?;
                to_json(self.port.forge_list_prs(query).await?)
            }
            FORGE_GET_PR => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForgeEntityReq {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    #[serde(default)]
                    repo: Option<vibex_core::ForgeRepoRef>,
                    number: u64,
                }
                let req: ForgeEntityReq = parse_args(args)?;
                if req.number == 0 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "number must be >= 1",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                to_json(
                    self.port
                        .forge_get_pr(req.workspace_id, req.repo, req.number)
                        .await?,
                )
            }
            FORGE_LIST_ISSUES => {
                let query: vibex_core::IssueListQuery = parse_args(args)?;
                self.ensure_optional_workspace_id_allowed(p, query.workspace_id.as_ref())
                    .await?;
                to_json(self.port.forge_list_issues(query).await?)
            }
            FORGE_GET_ISSUE => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForgeEntityReq {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    #[serde(default)]
                    repo: Option<vibex_core::ForgeRepoRef>,
                    number: u64,
                }
                let req: ForgeEntityReq = parse_args(args)?;
                if req.number == 0 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "number must be >= 1",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                to_json(
                    self.port
                        .forge_get_issue(req.workspace_id, req.repo, req.number)
                        .await?,
                )
            }
            FORGE_LIST_CI_RUNS => {
                let query: vibex_core::CiRunListQuery = parse_args(args)?;
                self.ensure_optional_workspace_id_allowed(p, query.workspace_id.as_ref())
                    .await?;
                to_json(self.port.forge_list_ci_runs(query).await?)
            }
            FORGE_GET_FAILED_LOG => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForgeFailedLogReq {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    #[serde(default)]
                    repo: Option<vibex_core::ForgeRepoRef>,
                    run_id: u64,
                    #[serde(default)]
                    max_bytes: Option<usize>,
                }
                let req: ForgeFailedLogReq = parse_args(args)?;
                if req.run_id == 0 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "runId must be >= 1",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let max_bytes = req.max_bytes.unwrap_or(16_384).clamp(256, 65_536);
                to_json(
                    self.port
                        .forge_get_failed_log(req.workspace_id, req.repo, req.run_id, max_bytes)
                        .await?,
                )
            }
            FORGE_POST_COMMENT => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ForgePostCommentReq {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo: vibex_core::ForgeRepoRef,
                    entity_kind: vibex_core::ForgeEntityKind,
                    #[serde(alias = "entityNumber")]
                    number: u64,
                    body: String,
                }
                let req: ForgePostCommentReq = parse_args(args)?;
                if req.number == 0 || req.body.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "number must be >= 1 and body must not be empty",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let input = vibex_core::PostCommentInput {
                    repo: req.repo,
                    entity_kind: req.entity_kind,
                    entity_number: req.number,
                    body: req.body,
                };
                to_json(self.port.forge_post_comment(ctx, input).await?)
            }
            FORGE_CREATE_PR => {
                let input: vibex_core::CreateChangeRequestInput = parse_args(args)?;
                if input.title.trim().is_empty()
                    || input.base_ref.trim().is_empty()
                    || input.head_ref.trim().is_empty()
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "title, baseRef, and headRef must not be empty",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &input.workspace_id)
                    .await?;
                to_json(self.port.forge_create_pr(ctx, input).await?)
            }
            FORGE_GET_STATUS => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    workspace_id: WorkspaceId,
                    #[serde(default)]
                    branch: Option<String>,
                }
                let req: Req = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                to_json(
                    self.port
                        .forge_get_status(req.workspace_id, req.branch)
                        .await?,
                )
            }
            FORGE_GET_PR_DIFF => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    #[serde(default)]
                    repo: Option<vibex_core::ForgeRepoRef>,
                    number: u64,
                    #[serde(default)]
                    head_sha: Option<String>,
                }
                let req: Req = parse_args(args)?;
                if req.number == 0 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "number must be >= 1",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                to_json(
                    self.port
                        .forge_get_pr_diff(req.workspace_id, req.repo, req.number, req.head_sha)
                        .await?,
                )
            }
            FORGE_STAGE_REVIEW_DRAFT => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo_key: String,
                    pr_number: u64,
                    head_sha: String,
                    file_path: String,
                    #[serde(default)]
                    line_number: Option<u32>,
                    #[serde(default)]
                    side: Option<String>,
                    body: String,
                }
                let req: Req = parse_args(args)?;
                if req.pr_number == 0
                    || req.repo_key.trim().is_empty()
                    || req.file_path.trim().is_empty()
                    || req.body.trim().is_empty()
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "repoKey, prNumber, filePath, and body are required",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                to_json(
                    self.port
                        .forge_stage_review_draft(
                            req.repo_key,
                            req.pr_number,
                            req.head_sha,
                            req.file_path,
                            req.line_number,
                            req.side,
                            req.body,
                        )
                        .await?,
                )
            }
            FORGE_LINK_SESSION => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    session_id: VibexSessionId,
                    repo_key: String,
                    entity_kind: vibex_core::ForgeEntityKind,
                    entity_number: u64,
                    #[serde(default)]
                    strength: Option<vibex_core::ForgeLinkStrength>,
                }
                let req: Req = parse_args(args)?;
                if req.entity_number == 0 || req.repo_key.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "repoKey and entityNumber >= 1 are required",
                    ));
                }
                self.ensure_session_allowed(p, &req.session_id).await?;
                let input = vibex_core::LinkSessionForgeInput {
                    session_id: req.session_id,
                    repo_key: req.repo_key,
                    entity_kind: req.entity_kind,
                    entity_number: req.entity_number,
                    strength: req
                        .strength
                        .unwrap_or(vibex_core::ForgeLinkStrength::Strong),
                    source: vibex_core::ForgeLinkSource::Manual,
                };
                to_json(self.port.forge_link_session(input).await?)
            }
            FORGE_SUBMIT_REVIEW => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo: vibex_core::ForgeRepoRef,
                    pr_number: u64,
                    event: vibex_core::ReviewEvent,
                    #[serde(default)]
                    body: String,
                    #[serde(default)]
                    include_local_drafts: bool,
                }
                let req: Req = parse_args(args)?;
                if req.event == vibex_core::ReviewEvent::Approve {
                    return Err(VibexError::permission(
                        "operator_forge_auto_approve_forbidden",
                        "automated PR approval is prohibited by §5.3 safety invariant; submit a comment review or request human approval",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let input = vibex_core::SubmitReviewInput {
                    repo: req.repo,
                    pr_number: req.pr_number,
                    event: req.event,
                    body: req.body,
                    include_local_drafts: req.include_local_drafts,
                    human_confirmed: false,
                };
                to_json(self.port.forge_submit_review(ctx, input).await?)
            }
            FORGE_CREATE_ISSUE => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo: vibex_core::ForgeRepoRef,
                    title: String,
                    #[serde(default)]
                    body: String,
                    #[serde(default)]
                    labels: Vec<String>,
                    #[serde(default)]
                    assignees: Vec<String>,
                    #[serde(default)]
                    session_id: Option<VibexSessionId>,
                }
                let req: Req = parse_args(args)?;
                if req.title.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "title must not be empty",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let input = vibex_core::CreateIssueInput {
                    repo: req.repo,
                    title: req.title,
                    body: req.body,
                    labels: req.labels,
                    assignees: req.assignees,
                    session_id: req.session_id,
                };
                to_json(self.port.forge_create_issue(ctx, input).await?)
            }
            FORGE_RERUN_CI => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo: vibex_core::ForgeRepoRef,
                    run_id: u64,
                    #[serde(default = "default_true_op")]
                    failed_only: bool,
                }
                fn default_true_op() -> bool {
                    true
                }
                let req: Req = parse_args(args)?;
                if req.run_id == 0 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "runId must be >= 1",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let input = vibex_core::RerunCiInput {
                    repo: req.repo,
                    run_id: req.run_id,
                    failed_only: req.failed_only,
                };
                to_json(self.port.forge_rerun_ci(ctx, input).await?)
            }
            FORGE_MERGE_PR => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo: vibex_core::ForgeRepoRef,
                    pr_number: u64,
                    method: vibex_core::MergeMethod,
                    expected_head_sha: String,
                    #[serde(default)]
                    delete_branch: bool,
                    #[serde(default)]
                    human_approved: bool,
                    #[serde(default)]
                    idempotency_key: Option<String>,
                }
                let req: Req = parse_args(args)?;
                if !req.human_approved {
                    return Err(VibexError::permission(
                        "operator_forge_human_approval_required",
                        "merging a pull request requires explicit human approval (`humanApproved: true`)",
                    ));
                }
                if req.expected_head_sha.trim().len() < 7
                    || req
                        .idempotency_key
                        .as_deref()
                        .is_none_or(|k| k.trim().is_empty())
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "expectedHeadSha (>= 7 chars) and idempotencyKey are required for pinned merge",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let input = vibex_core::MergeChangeRequestInput {
                    repo: req.repo,
                    pr_number: req.pr_number,
                    method: req.method,
                    expected_head_sha: req.expected_head_sha,
                    delete_branch: req.delete_branch,
                    commit_title: None,
                    commit_message: None,
                };
                to_json(self.port.forge_merge_pr(ctx, input).await?)
            }
            FORGE_CLOSE_PR => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Req {
                    #[serde(default)]
                    workspace_id: Option<WorkspaceId>,
                    repo: vibex_core::ForgeRepoRef,
                    pr_number: u64,
                    #[serde(default)]
                    comment: Option<String>,
                    #[serde(default)]
                    human_approved: bool,
                    #[serde(default)]
                    idempotency_key: Option<String>,
                }
                let req: Req = parse_args(args)?;
                if !req.human_approved {
                    return Err(VibexError::permission(
                        "operator_forge_human_approval_required",
                        "closing a pull request requires explicit human approval (`humanApproved: true`)",
                    ));
                }
                if req.pr_number == 0
                    || req
                        .idempotency_key
                        .as_deref()
                        .is_none_or(|k| k.trim().is_empty())
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "prNumber >= 1 and idempotencyKey are required",
                    ));
                }
                self.ensure_optional_workspace_id_allowed(p, req.workspace_id.as_ref())
                    .await?;
                let input = vibex_core::CloseChangeRequestInput {
                    repo: req.repo,
                    pr_number: req.pr_number,
                    comment: req.comment,
                };
                to_json(self.port.forge_close_pr(ctx, input).await?)
            }
            LIST_AUTOMATIONS => {
                let req: OperatorListAutomationsToolRequest = parse_args(args)?;
                if req.list.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "list.limit must be >= 1",
                    ));
                }
                if let Some(ref ws_id) = req.list.workspace_id {
                    self.ensure_workspace_id_allowed(p, ws_id).await?;
                }
                let graphs = self.port.list_automations(req.list).await?;
                let filtered: Vec<_> = graphs
                    .into_iter()
                    .filter(|g| check_graph_allowed(p, g).is_ok())
                    .collect();
                to_json(filtered)
            }
            CREATE_AUTOMATION => {
                let req: OperatorCreateAutomationToolRequest = parse_args(args)?;
                check_workspace_allowed(p, &req.create.workspace_root)?;
                if let Some(kind) = req.create.provider_kind {
                    check_agent_allowed(p, agent_id_for_provider_kind(kind).as_str())?;
                }
                to_json(self.port.create_automation(ctx, req.create).await?)
            }
            UPDATE_AUTOMATION => {
                let req: OperatorUpdateAutomationToolRequest = parse_args(args)?;
                self.ensure_graph_allowed(p, &req.update.id).await?;
                if let Some(ref next_ws) = req.update.workspace_root {
                    check_workspace_allowed(p, next_ws)?;
                }
                if let Some(kind) = req.update.provider_kind {
                    check_agent_allowed(p, agent_id_for_provider_kind(kind).as_str())?;
                }
                to_json(self.port.update_automation(ctx, req.update).await?)
            }
            PAUSE_AUTOMATION => {
                let req: OperatorAutomationRefRequest = parse_args(args)?;
                self.ensure_graph_allowed(p, &req.graph_id).await?;
                to_json(
                    self.port
                        .set_automation_status(ctx, req.graph_id, AutomationGraphStatus::Paused)
                        .await?,
                )
            }
            RESUME_AUTOMATION => {
                let req: OperatorAutomationRefRequest = parse_args(args)?;
                self.ensure_graph_allowed(p, &req.graph_id).await?;
                to_json(
                    self.port
                        .set_automation_status(ctx, req.graph_id, AutomationGraphStatus::Active)
                        .await?,
                )
            }
            ARCHIVE_AUTOMATION => {
                let req: OperatorAutomationRefRequest = parse_args(args)?;
                self.ensure_graph_allowed(p, &req.graph_id).await?;
                to_json(self.port.archive_automation(ctx, req.graph_id).await?)
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    #[inline(never)]
    async fn dispatch_tool_group_4(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;
        let p = &ctx.principal;

        match tool_name {
            RUN_AUTOMATION => {
                let req: OperatorRunAutomationToolRequest = parse_args(args)?;
                self.ensure_graph_allowed(p, &req.start.graph_id).await?;
                to_json(self.port.run_automation(ctx, req.start).await?)
            }
            LIST_AUTOMATION_RUNS => {
                let req: OperatorListAutomationRunsToolRequest = parse_args(args)?;
                if req.list.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "list.limit must be >= 1",
                    ));
                }
                if let Some(ref gid) = req.list.graph_id {
                    self.ensure_graph_allowed(p, gid).await?;
                }
                let runs = self.port.list_automation_runs(req.list).await?;
                if p.workspace_allowlist.is_empty() && p.agent_allowlist.is_empty() {
                    return to_json(runs);
                }
                let mut cache: HashMap<vibex_core::AutomationGraphId, bool> = HashMap::new();
                let mut filtered = Vec::new();
                for run in runs {
                    let ok = if let Some(&cached) = cache.get(&run.graph_id) {
                        cached
                    } else {
                        let allowed = self.ensure_graph_allowed(p, &run.graph_id).await.is_ok();
                        cache.insert(run.graph_id.clone(), allowed);
                        allowed
                    };
                    if ok {
                        filtered.push(run);
                    }
                }
                to_json(filtered)
            }
            CANCEL_AUTOMATION_RUN => {
                let req: OperatorCancelAutomationRunToolRequest = parse_args(args)?;
                let run = self
                    .port
                    .get_automation_run(req.cancel.run_id.clone())
                    .await?;
                self.ensure_graph_allowed(p, &run.graph_id).await?;
                to_json(self.port.cancel_automation_run(ctx, req.cancel).await?)
            }
            LIST_SCHEDULED_TASKS => {
                let req: OperatorListScheduledTasksToolRequest = parse_args(args)?;
                if req.list.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "list.limit must be >= 1",
                    ));
                }
                if let Some(ref ws_id) = req.list.workspace_id {
                    self.ensure_workspace_id_allowed(p, ws_id).await?;
                }
                let tasks = self.port.list_scheduled_tasks(req.list).await?;
                let filtered: Vec<_> = tasks
                    .into_iter()
                    .filter(|t| check_scheduled_task_allowed(p, t).is_ok())
                    .collect();
                to_json(filtered)
            }
            CREATE_SCHEDULED_TASK => {
                let req: OperatorCreateScheduledTaskToolRequest = parse_args(args)?;
                check_workspace_allowed(p, &req.create.workspace_root)?;
                check_agent_allowed(
                    p,
                    agent_id_for_provider_kind(req.create.provider_kind).as_str(),
                )?;
                to_json(self.port.create_scheduled_task(ctx, req.create).await?)
            }
            UPDATE_SCHEDULED_TASK => {
                let req: OperatorUpdateScheduledTaskToolRequest = parse_args(args)?;
                self.ensure_scheduled_task_allowed(p, &req.update.id)
                    .await?;
                if let Some(ref ws) = req.update.workspace_root {
                    check_workspace_allowed(p, ws)?;
                }
                if let Some(kind) = req.update.provider_kind {
                    check_agent_allowed(p, agent_id_for_provider_kind(kind).as_str())?;
                }
                to_json(self.port.update_scheduled_task(ctx, req.update).await?)
            }
            SET_SCHEDULED_TASK_STATUS => {
                let req: OperatorSetScheduledTaskStatusToolRequest = parse_args(args)?;
                if !matches!(
                    req.status,
                    ScheduledTaskStatus::Active | ScheduledTaskStatus::Paused
                ) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "scheduled task status must be `active` or `paused`",
                    ));
                }
                self.ensure_scheduled_task_allowed(p, &req.task_id).await?;
                to_json(
                    self.port
                        .set_scheduled_task_status(ctx, req.task_id, req.status)
                        .await?,
                )
            }
            DELETE_SCHEDULED_TASK => {
                let req: OperatorScheduledTaskRefRequest = parse_args(args)?;
                self.ensure_scheduled_task_allowed(p, &req.task_id).await?;
                self.port
                    .delete_scheduled_task(ctx, req.task_id.clone())
                    .await?;
                to_json(serde_json::json!({ "deleted": true, "taskId": req.task_id }))
            }
            LIST_SCHEDULED_TASK_RUNS => {
                let req: OperatorListScheduledTaskRunsToolRequest = parse_args(args)?;
                if req.list.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "list.limit must be >= 1",
                    ));
                }
                if let Some(ref tid) = req.list.task_id {
                    self.ensure_scheduled_task_allowed(p, tid).await?;
                }
                if let Some(ref sid) = req.list.session_id {
                    self.ensure_session_allowed(p, sid).await?;
                }
                let runs = self.port.list_scheduled_task_runs(req.list).await?;
                if p.workspace_allowlist.is_empty() && p.agent_allowlist.is_empty() {
                    return to_json(runs);
                }
                let mut cache: HashMap<vibex_core::ScheduledTaskId, bool> = HashMap::new();
                let mut filtered = Vec::new();
                for run in runs {
                    let ok = if let Some(&cached) = cache.get(&run.task_id) {
                        cached
                    } else {
                        let allowed = self
                            .ensure_scheduled_task_allowed(p, &run.task_id)
                            .await
                            .is_ok();
                        cache.insert(run.task_id.clone(), allowed);
                        allowed
                    };
                    if ok {
                        filtered.push(run);
                    }
                }
                to_json(filtered)
            }
            LIST_PROVIDERS => {
                let req: OperatorListProvidersToolRequest = parse_args(args)?;
                if let Some(ref agent_id) = req.agent_id {
                    check_agent_allowed(p, agent_id.as_str())?;
                }
                let mut snapshot = self
                    .port
                    .list_providers(req.include_hidden, req.agent_id)
                    .await?;
                if !p.agent_allowlist.is_empty() {
                    snapshot
                        .provider_profiles
                        .retain(|prof| p.allows_agent(prof.agent_id.as_str()));
                    snapshot
                        .agent_model_provider_bindings
                        .retain(|b| p.allows_agent(b.agent_id.as_str()));
                    snapshot
                        .agent_model_route_bindings
                        .retain(|b| p.allows_agent(b.agent_id.as_str()));
                    snapshot
                        .agent_model_source_defaults
                        .retain(|d| p.allows_agent(d.agent_id.as_str()));
                }
                to_json(snapshot)
            }
            CREATE_MODEL_PROVIDER => {
                let req: OperatorCreateModelProviderToolRequest = parse_args(args)?;
                to_json(self.port.create_model_provider(ctx, req.create).await?)
            }
            UPDATE_MODEL_PROVIDER => {
                let req: OperatorUpdateModelProviderToolRequest = parse_args(args)?;
                let (patch, expected_revision) = req.resolve_patch()?;
                let target_id = patch.id.clone();
                let existing = self
                    .port
                    .list_providers(true, None)
                    .await?
                    .model_provider_profiles
                    .into_iter()
                    .find(|profile| profile.id == target_id)
                    .ok_or_else(|| {
                        VibexError::validation(
                            "model_provider_profile_not_found",
                            format!(
                                "model provider profile `{}` was not found",
                                target_id.as_str()
                            ),
                        )
                        .with_diagnostic("modelProviderProfileId", target_id.as_str())
                    })?;
                let update_req = patch.apply_to_profile(existing, expected_revision);
                to_json(self.port.update_model_provider(ctx, update_req).await?)
            }
            DELETE_MODEL_PROVIDER => {
                let req: OperatorDeleteModelProviderToolRequest = parse_args(args)?;
                self.port
                    .delete_model_provider(ctx, req.model_provider_profile_id.clone())
                    .await?;
                to_json(serde_json::json!({
                    "deleted": true,
                    "modelProviderProfileId": req.model_provider_profile_id
                }))
            }
            MUTATE_PROVIDER_SECRET => {
                let req: OperatorMutateProviderSecretToolRequest = parse_args(args)?;
                to_json(
                    self.port
                        .mutate_provider_secret(ctx, req.into_mutation_request())
                        .await?,
                )
            }
            TEST_MODEL_PROVIDER => {
                let req: OperatorModelProviderRefRequest = parse_args(args)?;
                to_json(
                    self.port
                        .test_model_provider(req.model_provider_profile_id)
                        .await?,
                )
            }
            FETCH_MODEL_PROVIDER_MODELS => {
                let req: OperatorModelProviderRefRequest = parse_args(args)?;
                to_json(
                    self.port
                        .fetch_model_provider_models(req.model_provider_profile_id)
                        .await?,
                )
            }
            BIND_MODEL_PROVIDER => {
                let req: OperatorBindModelProviderToolRequest = parse_args(args)?;
                match req.action {
                    OperatorModelProviderBindingAction::Create => {
                        let create = req.create.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`create` is required when action is `create`",
                            )
                        })?;
                        check_agent_allowed(p, create.agent_id.as_str())?;
                        to_json(self.port.create_model_provider_binding(ctx, create).await?)
                    }
                    OperatorModelProviderBindingAction::Update => {
                        let update = req.update.ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`update` is required when action is `update`",
                            )
                        })?;
                        check_agent_allowed(p, update.binding.agent_id.as_str())?;
                        to_json(self.port.update_model_provider_binding(ctx, update).await?)
                    }
                }
            }
            CREATE_PROVIDER_PROFILE => {
                let req: OperatorCreateProviderProfileToolRequest = parse_args(args)?;
                let agent_id = req
                    .create
                    .agent_id
                    .clone()
                    .unwrap_or_else(|| agent_id_for_provider_kind(req.create.kind));
                check_agent_allowed(p, agent_id.as_str())?;
                to_json(self.port.create_provider_profile(ctx, req.create).await?)
            }
            UPDATE_PROVIDER_PROFILE => {
                let req: OperatorUpdateProviderProfileToolRequest = parse_args(args)?;
                to_json(self.port.update_provider_profile(ctx, req.update).await?)
            }
            DELETE_PROVIDER_PROFILE => {
                let req: OperatorDeleteProviderProfileToolRequest = parse_args(args)?;
                self.port
                    .delete_provider_profile(ctx, req.provider_profile_id.clone())
                    .await?;
                to_json(serde_json::json!({
                    "deleted": true,
                    "providerProfileId": req.provider_profile_id
                }))
            }
            CREATE_MODEL_ROUTE => {
                let req: OperatorCreateModelRouteToolRequest = parse_args(args)?;
                to_json(self.port.create_model_route(ctx, req.route).await?)
            }
            UPDATE_MODEL_ROUTE => {
                let req: OperatorUpdateModelRouteToolRequest = parse_args(args)?;
                to_json(self.port.update_model_route(ctx, req.update).await?)
            }
            DELETE_MODEL_ROUTE => {
                let req: OperatorDeleteModelRouteToolRequest = parse_args(args)?;
                let deleted = self
                    .port
                    .delete_model_route(ctx, req.model_route_id.clone())
                    .await?;
                to_json(serde_json::json!({
                    "deleted": deleted,
                    "modelRouteId": req.model_route_id
                }))
            }
            BIND_MODEL_ROUTE => {
                let req: OperatorBindModelRouteToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.agent_id.as_str())?;
                match req.action {
                    OperatorModelRouteBindAction::Bind => {
                        let binding = self
                            .port
                            .bind_model_route(
                                ctx,
                                req.agent_id,
                                req.model_route_id,
                                req.make_default,
                            )
                            .await?;
                        to_json(binding)
                    }
                    OperatorModelRouteBindAction::Unbind => {
                        let removed = self
                            .port
                            .unbind_model_route(
                                ctx,
                                req.agent_id.clone(),
                                req.model_route_id.clone(),
                            )
                            .await?;
                        to_json(serde_json::json!({
                            "removed": removed,
                            "agentId": req.agent_id,
                            "modelRouteId": req.model_route_id
                        }))
                    }
                    OperatorModelRouteBindAction::SetDefault => {
                        self.port
                            .set_agent_default_model_route(
                                ctx,
                                req.agent_id.clone(),
                                req.model_route_id.clone(),
                            )
                            .await?;
                        to_json(serde_json::json!({
                            "updated": true,
                            "agentId": req.agent_id,
                            "modelRouteId": req.model_route_id
                        }))
                    }
                }
            }
            SET_AGENT_MODEL_SOURCE_DEFAULT => {
                let req: OperatorSetAgentModelSourceDefaultToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.agent_id.as_str())?;
                let scope = req.scope.unwrap_or(ProviderProfileDefaultScope {
                    kind: vibex_core::ProviderDefaultScopeKind::Global,
                    project_id: None,
                    workspace_id: None,
                });
                let result = self
                    .port
                    .set_agent_model_source_default(ctx, req.agent_id.clone(), scope, req.source)
                    .await?;
                to_json(serde_json::json!({
                    "agentId": req.agent_id,
                    "default": result
                }))
            }
            LIST_AGENTS => {
                let req: OperatorListAgentsToolRequest = parse_args(args)?;
                let mut snapshot = self
                    .port
                    .list_agents(req.include_disabled, req.refresh_discovery)
                    .await?;
                if !p.agent_allowlist.is_empty() {
                    snapshot
                        .agents
                        .retain(|entry| p.allows_agent(entry.id.as_str()));
                    snapshot
                        .catalog
                        .agents
                        .retain(|entry| p.allows_agent(entry.id.as_str()));
                    snapshot
                        .auth_contexts
                        .retain(|ctx_item| p.allows_agent(ctx_item.agent_id.as_str()));
                }
                to_json(snapshot)
            }
            CREATE_CUSTOM_AGENT => {
                let req: OperatorCreateCustomAgentToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.create.agent_id.as_str())?;
                to_json(self.port.create_custom_agent(ctx, req.create).await?)
            }
            DELETE_CUSTOM_AGENT => {
                let req: OperatorDeleteCustomAgentToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.agent_id.as_str())?;
                self.port
                    .delete_custom_agent(ctx, req.agent_id.clone())
                    .await?;
                to_json(serde_json::json!({
                    "deleted": true,
                    "agentId": req.agent_id
                }))
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    #[inline(never)]
    async fn dispatch_tool_group_5(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;
        let p = &ctx.principal;

        match tool_name {
            UPDATE_AGENT_CONFIG => {
                let req: OperatorUpdateAgentConfigToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.update.agent_id.as_str())?;
                to_json(self.port.update_agent_config(ctx, req.update).await?)
            }
            MANAGE_AGENT_INSTALL => {
                let req: OperatorManageAgentInstallToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.agent_id.as_str())?;
                to_json(
                    self.port
                        .manage_agent_install(ctx, req.agent_id, req.action)
                        .await?,
                )
            }
            AGENT_AUTH_STATUS => {
                let req: OperatorAgentAuthStatusToolRequest = parse_args(args)?;
                check_agent_allowed(p, req.agent_id.as_str())?;
                to_json(self.port.agent_auth_status(req).await?)
            }
            AGENT_AUTH_LOGIN => {
                let req: OperatorAgentAuthLoginToolRequest = parse_args(args)?;
                if req.method_id.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "methodId must not be empty",
                    ));
                }
                check_agent_allowed(p, req.agent_id.as_str())?;
                to_json(self.port.agent_auth_login(ctx, req).await?)
            }
            AGENT_AUTH_ACTION => {
                let req: OperatorAgentAuthActionToolRequest = parse_args(args)?;
                if let Some(ref agent_id) = req.agent_id {
                    check_agent_allowed(p, agent_id.as_str())?;
                }
                if req.action == OperatorAgentAuthActionKind::ForwardCallback
                    && req.callback.is_none()
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`callback` is required when action is `forward_callback`",
                    ));
                }
                if req.action == OperatorAgentAuthActionKind::Cancel && req.operation_id.is_none() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`operationId` is required when action is `cancel`",
                    ));
                }
                if req.action != OperatorAgentAuthActionKind::ForwardCallback
                    && req.auth_context_id.is_none()
                    && req.agent_id.is_none()
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "either `authContextId` or `agentId` is required",
                    ));
                }
                self.port.agent_auth_action(ctx, req).await
            }
            OPERATOR_STATUS => {
                let _: OperatorEmptyRequest = parse_args(args)?;
                to_json(self.status()?)
            }
            OPERATOR_UPDATE_CONFIG => {
                let req: OperatorUpdateConfigToolRequest = parse_args(args)?;
                let current = self.db.load_config()?;
                let next = req.apply_to(&current);
                next.validate()?;
                let saved = self.update_config(&next)?;
                self.port.apply_operator_config(saved.clone()).await?;
                let mut status = self.status()?;
                status.config = saved;
                to_json(status)
            }
            OPERATOR_LIST_PRINCIPALS => {
                let _: OperatorEmptyRequest = parse_args(args)?;
                let principals = self.list_principals()?;
                to_json(serde_json::json!({ "principals": principals }))
            }
            OPERATOR_GET_PRINCIPAL => {
                let req: OperatorPrincipalIdToolRequest = parse_args(args)?;
                let principal = self.get_principal(&req.principal_id)?.ok_or_else(|| {
                    VibexError::validation(
                        "operator_principal_not_found",
                        format!("operator principal `{}` was not found", req.principal_id),
                    )
                })?;
                to_json(principal)
            }
            OPERATOR_ISSUE_TOKEN => {
                let req: OperatorIssueTokenToolRequest = parse_args(args)?;
                let issued = self.issue_token(&req.into_issue_request())?;
                to_json(issued)
            }
            OPERATOR_UPDATE_PRINCIPAL => {
                let req: OperatorUpdatePrincipalRequest = parse_args(args)?;
                let updated = self.update_principal(&req)?;
                to_json(updated)
            }
            OPERATOR_REVEAL_TOKEN => {
                let req: OperatorPrincipalIdToolRequest = parse_args(args)?;
                let secret = self.reveal_token_secret(&req.principal_id)?;
                to_json(secret)
            }
            OPERATOR_ROTATE_TOKEN => {
                let req: OperatorRotateTokenRequest = parse_args(args)?;
                let rotated = self.rotate_token(&req)?;
                to_json(rotated)
            }
            OPERATOR_REVOKE_PRINCIPAL => {
                let req: OperatorPrincipalIdToolRequest = parse_args(args)?;
                let revoked = self.revoke_principal(&req.principal_id)?;
                to_json(revoked)
            }
            OPERATOR_DELETE_PRINCIPAL => {
                let req: OperatorPrincipalIdToolRequest = parse_args(args)?;
                let deleted = self.delete_principal(&req.principal_id)?;
                to_json(deleted)
            }
            OPERATOR_LIST_AUDIT => {
                let req: OperatorAuditListRequest = parse_args(args)?;
                if req.limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`limit` must be >= 1",
                    ));
                }
                let records = self.list_audit(&req)?;
                to_json(serde_json::json!({ "records": records }))
            }
            LIST_REMOTE_INSTANCES => {
                let _: OperatorEmptyRequest = parse_args(args)?;
                self.port.list_remote_instances().await
            }
            MANAGE_REMOTE_INSTANCE => {
                let req: OperatorManageRemoteInstanceToolRequest = parse_args(args)?;
                match req.action {
                    OperatorRemoteInstanceAction::AddPairingCode => {
                        if req
                            .pairing_input
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`pairingInput` is required when action is `add_pairing_code`",
                            ));
                        }
                    }
                    OperatorRemoteInstanceAction::Rename => {
                        if req
                            .instance_id
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                            || req
                                .display_name
                                .as_deref()
                                .map(str::trim)
                                .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`instanceId` and `displayName` are required when action is `rename`",
                            ));
                        }
                    }
                    OperatorRemoteInstanceAction::Switch | OperatorRemoteInstanceAction::Remove => {
                        if req
                            .instance_id
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`instanceId` is required for `switch` or `remove`",
                            ));
                        }
                    }
                }
                self.port.manage_remote_instance(ctx, req).await
            }
            MANAGE_SSH_CONNECTION => {
                let req: OperatorManageSshConnectionToolRequest = parse_args(args)?;
                match req.action {
                    OperatorSshConnectionAction::UpsertProfile => {
                        if req.profile.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`profile` object is required when action is `upsert_profile`",
                            ));
                        }
                    }
                    OperatorSshConnectionAction::DeleteProfile
                    | OperatorSshConnectionAction::Connect
                    | OperatorSshConnectionAction::Disconnect
                    | OperatorSshConnectionAction::Provision => {
                        if req
                            .profile_id
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`profileId` is required for this SSH connection action",
                            ));
                        }
                    }
                    OperatorSshConnectionAction::ListProfiles
                    | OperatorSshConnectionAction::DiscoverConfig
                    | OperatorSshConnectionAction::Status => {}
                }
                self.port.manage_ssh_connection(ctx, req).await
            }
            MANAGE_WSL_CONNECTION => {
                let req: OperatorManageWslConnectionToolRequest = parse_args(args)?;
                match req.action {
                    OperatorWslConnectionAction::UpsertProfile => {
                        if req.profile.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`profile` object is required when action is `upsert_profile`",
                            ));
                        }
                    }
                    OperatorWslConnectionAction::DeleteProfile
                    | OperatorWslConnectionAction::Connect
                    | OperatorWslConnectionAction::Disconnect
                    | OperatorWslConnectionAction::Provision => {
                        if req
                            .profile_id
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`profileId` is required for this WSL connection action",
                            ));
                        }
                    }
                    OperatorWslConnectionAction::ListProfiles
                    | OperatorWslConnectionAction::DiscoverDistros
                    | OperatorWslConnectionAction::Status => {}
                }
                self.port.manage_wsl_connection(ctx, req).await
            }
            CLONE_SESSIONS => {
                let req: OperatorCloneSessionsToolRequest = parse_args(args)?;
                match req.scope {
                    OperatorSessionCloneScope::Single => {
                        if req.session_ids.len() != 1 {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`sessionIds` must contain exactly 1 sessionId when scope is `single`",
                            ));
                        }
                    }
                    OperatorSessionCloneScope::Batch => {
                        if req.session_ids.is_empty() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`sessionIds` must not be empty when scope is `batch`",
                            ));
                        }
                    }
                    OperatorSessionCloneScope::Group => {
                        if req
                            .group_id
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`groupId` is required when scope is `group`",
                            ));
                        }
                    }
                    OperatorSessionCloneScope::Folder => {
                        if req
                            .folder_id
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty)
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`folderId` is required when scope is `folder`",
                            ));
                        }
                    }
                    OperatorSessionCloneScope::Project => {
                        if req.project_id.is_none() && req.source_workspace_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`projectId` or `sourceWorkspaceId` is required when scope is `project`",
                            ));
                        }
                    }
                }
                for sid in &req.session_ids {
                    self.ensure_session_allowed(p, sid).await?;
                }
                if let Some(ref ws_id) = req.source_workspace_id {
                    self.ensure_workspace_id_allowed(p, ws_id).await?;
                }
                if let Some(ref ws_id) = req.target_workspace_id {
                    self.ensure_workspace_id_allowed(p, ws_id).await?;
                }
                if let Some(ref root) = req.target_workspace_root {
                    check_workspace_allowed(p, root)?;
                }
                self.port.clone_sessions(ctx, req).await
            }
            EXPORT_SESSION_CLONE_BUNDLE => {
                let req: OperatorExportSessionCloneBundleToolRequest = parse_args(args)?;
                if req.session_ids.is_empty()
                    || req.session_ids.len() > MAX_CLONE_SESSIONS_PER_BUNDLE
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        format!(
                            "`sessionIds` must contain between 1 and {MAX_CLONE_SESSIONS_PER_BUNDLE} sessions"
                        ),
                    ));
                }
                for sid in &req.session_ids {
                    self.ensure_session_allowed(p, sid).await?;
                }
                let bundle = self
                    .port
                    .export_session_clone_bundle(SessionCloneExportRequest {
                        session_ids: req.session_ids,
                        include_native_artifacts: req.include_native_artifacts,
                        max_inline_artifact_bytes: req.max_inline_artifact_bytes,
                    })
                    .await?;
                to_json(bundle)
            }
            IMPORT_SESSION_CLONE_BUNDLE => {
                let req: OperatorImportSessionCloneBundleToolRequest = parse_args(args)?;
                let import_req = if let Some(direct) = req.import {
                    direct
                } else if let Some(bundle) = req.bundle {
                    let target_root = if let Some(root) = req
                        .target_workspace_root
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        root.to_string()
                    } else if let Some(ref ws_id) = req.target_workspace_id {
                        self.ensure_workspace_id_allowed(p, ws_id).await?;
                        self.port.get_workspace(ws_id.clone()).await?.root_path
                    } else {
                        return Err(VibexError::validation(
                            "operator_invalid_arguments",
                            "`targetWorkspaceId` or `targetWorkspaceRoot` is required when importing `bundle`",
                        ));
                    };
                    SessionCloneImportRequest {
                        source_workspace_root: bundle.source_workspace_root,
                        target_workspace_root: target_root,
                        workspace_mode: req
                            .workspace_mode
                            .unwrap_or(WorkspaceMode::CurrentCheckout),
                        sessions: bundle
                            .sessions
                            .into_iter()
                            .map(|session| {
                                let mapped_runtime_selection = session.runtime_selection.clone();
                                ImportCloneSessionEntry {
                                    session,
                                    mapped_runtime_selection,
                                }
                            })
                            .collect(),
                        root_map: None,
                        rewrite_prose: false,
                    }
                } else {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "either `import` or `bundle` is required",
                    ));
                };
                check_workspace_allowed(p, &import_req.target_workspace_root)?;
                for entry in &import_req.sessions {
                    check_agent_allowed(p, entry.session.agent_id.as_str())?;
                }
                import_req.validate()?;
                to_json(
                    self.port
                        .import_session_clone_bundle(ctx, import_req)
                        .await?,
                )
            }
            TRANSFER_SESSION_CLONE_ARTIFACT => {
                let req: OperatorTransferSessionCloneArtifactToolRequest = parse_args(args)?;
                if req.action == OperatorSessionCloneArtifactAction::UploadChunk
                    && (req.total_chunks.is_none()
                        || req
                            .data_base64
                            .as_deref()
                            .map(str::trim)
                            .is_none_or(str::is_empty))
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`totalChunks` and `dataBase64` are required when action is `upload_chunk`",
                    ));
                }
                self.port.transfer_session_clone_artifact(ctx, req).await
            }
            LIST_TERMINALS => {
                let req: vibex_core::OperatorListTerminalsToolRequest = parse_args(args)?;
                let mut terminals = Vec::new();
                if let Some(workspace_id) = req.workspace_id {
                    self.ensure_workspace_id_allowed(p, &workspace_id).await?;
                    terminals = self.port.list_terminals(workspace_id).await?;
                } else {
                    for ws in self.port.list_workspaces().await? {
                        if !p.allows_workspace(&ws.root_path) {
                            continue;
                        }
                        if let Ok(list) = self.port.list_terminals(ws.id).await {
                            terminals.extend(list);
                        }
                    }
                }
                Ok(serde_json::json!({ "terminals": terminals }))
            }
            READ_TERMINAL_OUTPUT => {
                let req: vibex_core::OperatorReadTerminalOutputToolRequest = parse_args(args)?;
                if let Some(since) = req.since_sequence
                    && since < 1
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`sinceSequence` must be >= 1",
                    ));
                }
                if let Some(max) = req.max_chunks
                    && (max == 0 || max > 500)
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`maxChunks` must be between 1 and 500",
                    ));
                }
                let mut snapshot = self.port.read_terminal_output(req.terminal_id).await?;
                self.ensure_workspace_id_allowed(p, &snapshot.session.workspace_id)
                    .await?;
                if let Some(since) = req.since_sequence {
                    snapshot.chunks.retain(|chunk| chunk.sequence >= since);
                }
                let max_chunks = req.max_chunks.unwrap_or(500);
                if snapshot.chunks.len() > max_chunks {
                    let drop_count = snapshot.chunks.len() - max_chunks;
                    snapshot.chunks.drain(0..drop_count);
                }
                to_json(snapshot)
            }
            CREATE_TERMINAL => {
                let req: vibex_core::OperatorCreateTerminalToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                let rows = req.rows.unwrap_or(24);
                let cols = req.cols.unwrap_or(80);
                if rows == 0 || rows > 500 || cols == 0 || cols > 500 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`rows` and `cols` must be between 1 and 500",
                    ));
                }
                if let Some(cwd) = req.cwd.as_deref()
                    && !cwd.trim().is_empty()
                    && !p.allows_workspace(cwd)
                {
                    return Err(VibexError::permission(
                        "operator_workspace_denied",
                        format!("principal is not authorized for terminal cwd `{cwd}`"),
                    ));
                }
                let created = self
                    .port
                    .create_terminal(
                        ctx,
                        vibex_core::TerminalCreateRequest {
                            workspace_id: req.workspace_id,
                            title: req.title,
                            shell: req.shell,
                            cwd: req.cwd,
                            rows,
                            cols,
                        },
                    )
                    .await?;
                to_json(created)
            }
            SEND_TERMINAL_INPUT => {
                let req: vibex_core::OperatorSendTerminalInputToolRequest = parse_args(args)?;
                let snapshot = self
                    .port
                    .read_terminal_output(req.terminal_id.clone())
                    .await?;
                self.ensure_workspace_id_allowed(p, &snapshot.session.workspace_id)
                    .await?;
                let mut data = req.data;
                if req.append_newline && !data.ends_with('\r') && !data.ends_with('\n') {
                    data.push('\r');
                }
                let bytes_written = data.len();
                self.port
                    .send_terminal_input(
                        ctx,
                        vibex_core::TerminalWriteRequest {
                            terminal_id: req.terminal_id.clone(),
                            data,
                        },
                    )
                    .await?;
                Ok(serde_json::json!({
                    "terminalId": req.terminal_id,
                    "bytesWritten": bytes_written,
                }))
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    #[inline(never)]
    async fn dispatch_tool_group_6(
        &self,
        ctx: &OperatorCallContext,
        tool_name: &str,
        args: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        use tool_names::*;
        let p = &ctx.principal;

        match tool_name {
            RESIZE_TERMINAL => {
                let req: vibex_core::OperatorResizeTerminalToolRequest = parse_args(args)?;
                if req.rows == 0 || req.rows > 500 || req.cols == 0 || req.cols > 500 {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`rows` and `cols` must be between 1 and 500",
                    ));
                }
                let snapshot = self
                    .port
                    .read_terminal_output(req.terminal_id.clone())
                    .await?;
                self.ensure_workspace_id_allowed(p, &snapshot.session.workspace_id)
                    .await?;
                let session = self
                    .port
                    .resize_terminal(
                        ctx,
                        vibex_core::TerminalResizeRequest {
                            terminal_id: req.terminal_id,
                            rows: req.rows,
                            cols: req.cols,
                        },
                    )
                    .await?;
                to_json(session)
            }
            CLOSE_TERMINAL => {
                let req: vibex_core::OperatorCloseTerminalToolRequest = parse_args(args)?;
                let snapshot = self
                    .port
                    .read_terminal_output(req.terminal_id.clone())
                    .await?;
                self.ensure_workspace_id_allowed(p, &snapshot.session.workspace_id)
                    .await?;
                let session = self.port.close_terminal(ctx, req.terminal_id).await?;
                to_json(session)
            }
            RESTART_TERMINAL => {
                let req: vibex_core::OperatorRestartTerminalToolRequest = parse_args(args)?;
                let snapshot = self
                    .port
                    .read_terminal_output(req.terminal_id.clone())
                    .await?;
                self.ensure_workspace_id_allowed(p, &snapshot.session.workspace_id)
                    .await?;
                let session = self
                    .port
                    .restart_terminal(ctx, req.terminal_id, req.shell)
                    .await?;
                to_json(session)
            }
            LIST_IM_CHANNELS => {
                let req: vibex_core::OperatorListImChannelsToolRequest = parse_args(args)?;
                self.port.list_im_channels(req).await
            }
            CREATE_IM_CHANNEL => {
                let req: vibex_core::OperatorCreateImChannelToolRequest = parse_args(args)?;
                if req.draft.display_name.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`draft.displayName` must not be empty",
                    ));
                }
                if let Some(ref defaults) = req.draft.default_session {
                    check_workspace_allowed(p, &defaults.workspace_root)?;
                    check_agent_allowed(p, defaults.agent_id.as_str())?;
                }
                to_json(self.port.create_im_channel(ctx, req).await?)
            }
            UPDATE_IM_CHANNEL => {
                let req: vibex_core::OperatorUpdateImChannelToolRequest = parse_args(args)?;
                if req.default_session.is_some() && req.clear_default_session {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "cannot set both `defaultSession` and `clearDefaultSession`",
                    ));
                }
                if req.locale.is_some() && req.clear_locale {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "cannot set both `locale` and `clearLocale`",
                    ));
                }
                if req.enabled.is_none()
                    && req.bot_token.is_none()
                    && req.app_secret.is_none()
                    && req.default_session.is_none()
                    && !req.clear_default_session
                    && req.event_filter.is_none()
                    && req.locale.is_none()
                    && !req.clear_locale
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "at least one IM channel update field must be provided",
                    ));
                }
                if let Some(ref defaults) = req.default_session {
                    check_workspace_allowed(p, &defaults.workspace_root)?;
                    check_agent_allowed(p, defaults.agent_id.as_str())?;
                }
                to_json(self.port.update_im_channel(ctx, req).await?)
            }
            DELETE_IM_CHANNEL => {
                let req: vibex_core::OperatorDeleteImChannelToolRequest = parse_args(args)?;
                self.port
                    .delete_im_channel(ctx, req.channel_id.clone())
                    .await?;
                Ok(serde_json::json!({ "deleted": true, "channelId": req.channel_id }))
            }
            TEST_IM_CHANNEL => {
                let req: vibex_core::OperatorTestImChannelToolRequest = parse_args(args)?;
                to_json(self.port.test_im_channel(req.channel_id).await?)
            }
            MANAGE_IM_PAIRING => {
                let req: vibex_core::OperatorManageImPairingToolRequest = parse_args(args)?;
                match req.action {
                    vibex_core::OperatorImPairingAction::CreatePairingCode => {
                        if req.channel_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`channelId` is required for action `create_pairing_code`",
                            ));
                        }
                        if req.scope == Some(vibex_core::ImPairingScope::Group)
                            && req
                                .target_chat_id
                                .as_deref()
                                .is_none_or(|v| v.trim().is_empty())
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`targetChatId` is required when `scope` is `group`",
                            ));
                        }
                    }
                    vibex_core::OperatorImPairingAction::ListPrincipals
                    | vibex_core::OperatorImPairingAction::ListBindings => {
                        if req.channel_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`channelId` is required for this action",
                            ));
                        }
                    }
                    vibex_core::OperatorImPairingAction::RevokePrincipal => {
                        if req.principal_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`principalId` is required for action `revoke_principal`",
                            ));
                        }
                    }
                    vibex_core::OperatorImPairingAction::RevokeBinding => {
                        if req.binding_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`bindingId` is required for action `revoke_binding`",
                            ));
                        }
                    }
                }
                self.port.manage_im_pairing(ctx, req).await
            }
            REMOTE_PAIRING_STATUS => {
                let req: vibex_core::OperatorRemotePairingStatusToolRequest = parse_args(args)?;
                if req.audit_limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`auditLimit` must be >= 1",
                    ));
                }
                self.port.remote_pairing_status(req).await
            }
            MANAGE_REMOTE_PAIRING => {
                let req: vibex_core::OperatorManageRemotePairingToolRequest = parse_args(args)?;
                match req.action {
                    vibex_core::OperatorRemotePairingAction::CancelPairingOffer => {
                        if req.offer_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`offerId` is required for action `cancel_pairing_offer`",
                            ));
                        }
                    }
                    vibex_core::OperatorRemotePairingAction::DecideLanPairing => {
                        if req.request_id.is_none() || req.approve.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`requestId` and `approve` are required for action `decide_lan_pairing`",
                            ));
                        }
                    }
                    vibex_core::OperatorRemotePairingAction::EnableDirect
                    | vibex_core::OperatorRemotePairingAction::EnableRelay => {
                        if req.origin.as_deref().is_none_or(|v| v.trim().is_empty()) {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`origin` is required for this action",
                            ));
                        }
                    }
                    vibex_core::OperatorRemotePairingAction::DisableMethod
                    | vibex_core::OperatorRemotePairingAction::RepairMethod => {
                        if req.method.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`method` is required for this action",
                            ));
                        }
                    }
                    vibex_core::OperatorRemotePairingAction::SetLocalClientsEnabled => {
                        if req.enabled.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`enabled` is required for action `set_local_clients_enabled`",
                            ));
                        }
                    }
                    vibex_core::OperatorRemotePairingAction::RenameRuntime => {
                        if req
                            .display_name
                            .as_deref()
                            .is_none_or(|v| v.trim().is_empty())
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`displayName` is required for action `rename_runtime`",
                            ));
                        }
                    }
                    vibex_core::OperatorRemotePairingAction::CreatePairingCode
                    | vibex_core::OperatorRemotePairingAction::CreatePairingOffer
                    | vibex_core::OperatorRemotePairingAction::StartLanPairing
                    | vibex_core::OperatorRemotePairingAction::CancelLanPairing
                    | vibex_core::OperatorRemotePairingAction::EnableTailscale
                    | vibex_core::OperatorRemotePairingAction::DisableAll => {}
                }
                self.port.manage_remote_pairing(ctx, req).await
            }
            LIST_PAIRED_DEVICES => {
                let req: vibex_core::OperatorListPairedDevicesToolRequest = parse_args(args)?;
                if req.audit_limit == Some(0) {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`auditLimit` must be >= 1",
                    ));
                }
                self.port.list_paired_devices(req).await
            }
            MANAGE_PAIRED_DEVICE => {
                let req: vibex_core::OperatorManagePairedDeviceToolRequest = parse_args(args)?;
                if req.action == vibex_core::OperatorPairedDeviceAction::Rename
                    && req
                        .display_name
                        .as_deref()
                        .is_none_or(|v| v.trim().is_empty())
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`displayName` is required for action `rename`",
                    ));
                }
                self.port.manage_paired_device(ctx, req).await
            }
            LIST_WORKTREES => {
                let req: vibex_core::OperatorListWorktreesToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                self.port.list_worktrees(req.workspace_id).await
            }
            WORKTREE_SNAPSHOT => {
                let req: vibex_core::OperatorWorktreeSnapshotToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                self.port
                    .worktree_snapshot(req.workspace_id, req.include_readiness)
                    .await
            }
            CREATE_WORKTREE => {
                let req: vibex_core::OperatorCreateWorktreeToolRequest = parse_args(args)?;
                if req.create.branch_name.trim().is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`create.branchName` must not be empty",
                    ));
                }
                self.ensure_workspace_id_allowed(p, &req.create.workspace_id)
                    .await?;
                if let Some(ref target_ws) = req.create.target_workspace_id {
                    self.ensure_workspace_id_allowed(p, target_ws).await?;
                }
                if let Some(ref wt_path) = req.create.worktree_path
                    && !wt_path.trim().is_empty()
                {
                    check_workspace_allowed(p, wt_path)?;
                }
                to_json(self.port.create_worktree(ctx, req.create).await?)
            }
            MANAGE_WORKTREE => {
                let req: vibex_core::OperatorManageWorktreeToolRequest = parse_args(args)?;
                self.ensure_workspace_id_allowed(p, &req.workspace_id)
                    .await?;
                match req.action {
                    vibex_core::OperatorWorktreeAction::RenameBranch => {
                        if req
                            .new_branch
                            .as_deref()
                            .is_none_or(|v| v.trim().is_empty())
                        {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`newBranch` is required for action `rename_branch`",
                            ));
                        }
                    }
                    vibex_core::OperatorWorktreeAction::SetReadiness => {
                        let Some(ref readiness) = req.readiness else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`readiness` is required for action `set_readiness`",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &readiness.workspace_id)
                            .await?;
                    }
                    vibex_core::OperatorWorktreeAction::MergePreflight
                    | vibex_core::OperatorWorktreeAction::MergePlan
                    | vibex_core::OperatorWorktreeAction::Merge => {
                        let Some(ref merge) = req.merge else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`merge` is required for merge actions",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &merge.workspace_id)
                            .await?;
                        if let Some(ref target_ws) = merge.target_workspace_id {
                            self.ensure_workspace_id_allowed(p, target_ws).await?;
                        }
                        if !merge.source_path.trim().is_empty() {
                            check_workspace_allowed(p, &merge.source_path)?;
                        }
                    }
                    vibex_core::OperatorWorktreeAction::ResolveConflict => {
                        let Some(ref resolve) = req.resolve_conflict else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`resolveConflict` is required for action `resolve_conflict`",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &resolve.workspace_id)
                            .await?;
                    }
                    vibex_core::OperatorWorktreeAction::StageConflicts => {
                        let Some(ref stage) = req.stage_conflicts else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`stageConflicts` is required for action `stage_conflicts`",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &stage.workspace_id)
                            .await?;
                    }
                    vibex_core::OperatorWorktreeAction::ContinueMerge
                    | vibex_core::OperatorWorktreeAction::AbortMerge => {
                        let Some(ref op) = req.operation else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`operation` is required for `continue_merge` and `abort_merge`",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &op.workspace_id)
                            .await?;
                    }
                    vibex_core::OperatorWorktreeAction::ArchivePreflight
                    | vibex_core::OperatorWorktreeAction::Archive => {
                        let Some(ref archive) = req.archive else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`archive` is required for archive actions",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &archive.workspace_id)
                            .await?;
                        if !archive.worktree_path.trim().is_empty() {
                            check_workspace_allowed(p, &archive.worktree_path)?;
                        }
                    }
                    vibex_core::OperatorWorktreeAction::RestorePreflight
                    | vibex_core::OperatorWorktreeAction::Restore => {
                        let Some(ref restore) = req.restore else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`restore` is required for restore actions",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &restore.workspace_id)
                            .await?;
                    }
                    vibex_core::OperatorWorktreeAction::DiscardPreflight
                    | vibex_core::OperatorWorktreeAction::Discard => {
                        let Some(ref discard) = req.discard else {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`discard` is required for discard actions",
                            ));
                        };
                        self.ensure_workspace_id_allowed(p, &discard.workspace_id)
                            .await?;
                        if !discard.worktree_path.trim().is_empty() {
                            check_workspace_allowed(p, &discard.worktree_path)?;
                        }
                    }
                }
                self.port.manage_worktree(ctx, req).await
            }
            OPEN_PROJECT => {
                let req: vibex_core::OperatorOpenProjectToolRequest = parse_args(args)?;
                let root_path = req.root_path.trim();
                if root_path.is_empty() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`rootPath` must not be empty",
                    ));
                }
                check_workspace_allowed(p, root_path)?;
                let (project, workspace) = self
                    .port
                    .open_project(
                        ctx,
                        vibex_core::OpenWorkspaceRequest {
                            root_path: root_path.to_string(),
                            mode: req.mode,
                        },
                    )
                    .await?;
                Ok(serde_json::json!({
                    "project": project,
                    "workspace": workspace,
                }))
            }
            DELETE_PROJECT => {
                let req: vibex_core::OperatorDeleteProjectToolRequest = parse_args(args)?;
                match (&req.project_id, &req.workspace_id) {
                    (Some(project_id), None) => {
                        if !p.workspace_allowlist.is_empty() {
                            let workspaces = self.port.list_workspaces().await?;
                            let matching: Vec<_> = workspaces
                                .into_iter()
                                .filter(|w| w.project_id == *project_id)
                                .collect();
                            if matching.is_empty() {
                                return Err(VibexError::permission(
                                    "operator_workspace_denied",
                                    format!(
                                        "principal is not authorized to delete project `{project_id}`"
                                    ),
                                ));
                            }
                            for ws in matching {
                                check_workspace_allowed(p, &ws.root_path)?;
                            }
                        }
                    }
                    (None, Some(workspace_id)) => {
                        self.ensure_workspace_id_allowed(p, workspace_id).await?;
                    }
                    _ => {
                        return Err(VibexError::validation(
                            "operator_invalid_arguments",
                            "provide exactly one of `projectId` or `workspaceId`",
                        ));
                    }
                }
                self.port.delete_project(ctx, req).await
            }
            LIST_RESOURCES => {
                let req: vibex_core::OperatorListResourcesToolRequest = parse_args(args)?;
                if let Some(workspace_id) = &req.workspace_id {
                    self.ensure_workspace_id_allowed(p, workspace_id).await?;
                }
                if let Some(agent_id) = &req.agent_id {
                    check_agent_allowed(p, agent_id.as_str())?;
                }
                let allowed_ws_ids: Option<std::collections::HashSet<WorkspaceId>> =
                    if p.workspace_allowlist.is_empty() {
                        None
                    } else {
                        Some(
                            self.port
                                .list_workspaces()
                                .await?
                                .into_iter()
                                .filter(|w| p.allows_workspace(&w.root_path))
                                .map(|w| w.id)
                                .collect(),
                        )
                    };
                let ws_visible = |ws: &Option<WorkspaceId>| -> bool {
                    if let Some(filter_ws) = &req.workspace_id
                        && let Some(item_ws) = ws
                        && item_ws != filter_ws
                    {
                        return false;
                    }
                    match (ws, &allowed_ws_ids) {
                        (Some(item_ws), Some(allowed)) => allowed.contains(item_ws),
                        _ => true,
                    }
                };

                let mut result = serde_json::Map::new();
                if matches!(
                    req.kind,
                    vibex_core::OperatorResourceKind::All | vibex_core::OperatorResourceKind::Mcp
                ) {
                    let mut servers: Vec<vibex_core::McpServer> = self
                        .port
                        .list_mcp_servers()
                        .await?
                        .into_iter()
                        .filter(|s| ws_visible(&s.workspace_id))
                        .filter(|s| match &req.agent_id {
                            Some(agent_id) => s
                                .agent_matrix
                                .iter()
                                .any(|m| m.agent_id == *agent_id && m.enabled),
                            None => true,
                        })
                        .collect();
                    if !p.agent_allowlist.is_empty() {
                        for s in &mut servers {
                            s.agent_matrix
                                .retain(|m| p.allows_agent(m.agent_id.as_str()));
                        }
                    }
                    result.insert("mcpServers".to_string(), to_json(servers)?);
                }
                if matches!(
                    req.kind,
                    vibex_core::OperatorResourceKind::All
                        | vibex_core::OperatorResourceKind::Skills
                ) {
                    let mut skills: Vec<vibex_core::Skill> = self
                        .port
                        .list_skills()
                        .await?
                        .into_iter()
                        .filter(|s| ws_visible(&s.workspace_id))
                        .filter(|s| match &req.agent_id {
                            Some(agent_id) => s
                                .agent_matrix
                                .iter()
                                .any(|m| m.agent_id == *agent_id && m.enabled),
                            None => true,
                        })
                        .collect();
                    if !p.agent_allowlist.is_empty() {
                        for s in &mut skills {
                            s.agent_matrix
                                .retain(|m| p.allows_agent(m.agent_id.as_str()));
                        }
                    }
                    result.insert("skills".to_string(), to_json(skills)?);
                }
                if matches!(
                    req.kind,
                    vibex_core::OperatorResourceKind::All
                        | vibex_core::OperatorResourceKind::Prompts
                ) {
                    let prompts: Vec<vibex_core::Prompt> = self
                        .port
                        .list_prompts()
                        .await?
                        .into_iter()
                        .filter(|item| ws_visible(&item.workspace_id))
                        .collect();
                    result.insert("prompts".to_string(), to_json(prompts)?);
                }
                Ok(serde_json::Value::Object(result))
            }
            MANAGE_MCP_SERVER => {
                let req: vibex_core::OperatorManageMcpServerToolRequest = parse_args(args)?;
                match req.action {
                    vibex_core::OperatorMcpServerAction::Create => {
                        let create = req.create.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`create` payload is required for action `create`",
                            )
                        })?;
                        if let Some(ws_id) = &create.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorMcpServerAction::Update => {
                        let update = req.update.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`update` payload is required for action `update`",
                            )
                        })?;
                        if let Some(ws_id) = &update.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorMcpServerAction::Delete => {
                        if req.mcp_server_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`mcpServerId` is required for action `delete`",
                            ));
                        }
                    }
                    vibex_core::OperatorMcpServerAction::SetAgentMatrix => {
                        if req.mcp_server_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`mcpServerId` is required for action `set_agent_matrix`",
                            ));
                        }
                        let matrix = req.agent_matrix.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`agentMatrix` is required for action `set_agent_matrix`",
                            )
                        })?;
                        for entry in matrix {
                            check_agent_allowed(p, entry.agent_id.as_str())?;
                        }
                    }
                    vibex_core::OperatorMcpServerAction::Validate => {
                        if req.validate.is_none() && req.mcp_server_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "provide `validate` or `mcpServerId` for action `validate`",
                            ));
                        }
                        if let Some(ws_id) = req
                            .validate
                            .as_ref()
                            .and_then(|v| v.candidate.as_ref())
                            .and_then(|c| c.workspace_id.as_ref())
                        {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorMcpServerAction::Discover => {
                        if let Some(agent_id) = &req.source_agent_id {
                            check_agent_allowed(p, agent_id.as_str())?;
                        }
                    }
                    vibex_core::OperatorMcpServerAction::Import => {
                        let import = req.import.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`import` payload is required for action `import`",
                            )
                        })?;
                        if import.selections.is_empty() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`import.selections` must not be empty",
                            ));
                        }
                        for sel in &import.selections {
                            check_agent_allowed(p, sel.source_agent_id.as_str())?;
                            for agent_id in &sel.enable_agent_ids {
                                check_agent_allowed(p, agent_id.as_str())?;
                            }
                            if let Some(ws_id) = &sel.candidate.workspace_id {
                                self.ensure_workspace_id_allowed(p, ws_id).await?;
                            }
                        }
                    }
                }
                self.port.manage_mcp_server(ctx, req).await
            }
            MANAGE_SKILL => {
                let req: vibex_core::OperatorManageSkillToolRequest = parse_args(args)?;
                match req.action {
                    vibex_core::OperatorSkillAction::Create => {
                        let create = req.create.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`create` payload is required for action `create`",
                            )
                        })?;
                        if let Some(ws_id) = &create.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorSkillAction::Update => {
                        let update = req.update.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`update` payload is required for action `update`",
                            )
                        })?;
                        if let Some(ws_id) = &update.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorSkillAction::Delete => {
                        if req.skill_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`skillId` is required for action `delete`",
                            ));
                        }
                    }
                    vibex_core::OperatorSkillAction::SetAgentMatrix => {
                        if req.skill_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`skillId` is required for action `set_agent_matrix`",
                            ));
                        }
                        let matrix = req.agent_matrix.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`agentMatrix` is required for action `set_agent_matrix`",
                            )
                        })?;
                        for entry in matrix {
                            check_agent_allowed(p, entry.agent_id.as_str())?;
                        }
                    }
                    vibex_core::OperatorSkillAction::Validate => {
                        if req.validate.is_none() && req.skill_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "provide `validate` or `skillId` for action `validate`",
                            ));
                        }
                        if let Some(ws_id) = req
                            .validate
                            .as_ref()
                            .and_then(|v| v.candidate.as_ref())
                            .and_then(|c| c.workspace_id.as_ref())
                        {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorSkillAction::Discover => {
                        if let Some(agent_id) = &req.source_agent_id {
                            check_agent_allowed(p, agent_id.as_str())?;
                        }
                        if let Some(ws_id) = &req.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorSkillAction::Import => {
                        let import = req.import.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`import` payload is required for action `import`",
                            )
                        })?;
                        if import.selections.is_empty() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`import.selections` must not be empty",
                            ));
                        }
                        for sel in &import.selections {
                            check_agent_allowed(p, sel.source_agent_id.as_str())?;
                            for agent_id in &sel.enable_agent_ids {
                                check_agent_allowed(p, agent_id.as_str())?;
                            }
                        }
                    }
                }
                self.port.manage_skill(ctx, req).await
            }
            MANAGE_PROMPT => {
                let req: vibex_core::OperatorManagePromptToolRequest = parse_args(args)?;
                match req.action {
                    vibex_core::OperatorPromptAction::Create => {
                        let create = req.create.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`create` payload is required for action `create`",
                            )
                        })?;
                        if let Some(ws_id) = &create.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorPromptAction::Update => {
                        let update = req.update.as_ref().ok_or_else(|| {
                            VibexError::validation(
                                "operator_invalid_arguments",
                                "`update` payload is required for action `update`",
                            )
                        })?;
                        if let Some(ws_id) = &update.workspace_id {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                    vibex_core::OperatorPromptAction::Delete => {
                        if req.prompt_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "`promptId` is required for action `delete`",
                            ));
                        }
                    }
                    vibex_core::OperatorPromptAction::Validate => {
                        if req.validate.is_none() && req.prompt_id.is_none() {
                            return Err(VibexError::validation(
                                "operator_invalid_arguments",
                                "provide `validate` or `promptId` for action `validate`",
                            ));
                        }
                        if let Some(ws_id) = req
                            .validate
                            .as_ref()
                            .and_then(|v| v.candidate.as_ref())
                            .and_then(|c| c.workspace_id.as_ref())
                        {
                            self.ensure_workspace_id_allowed(p, ws_id).await?;
                        }
                    }
                }
                self.port.manage_prompt(ctx, req).await
            }
            GET_AGENT_QUOTAS => {
                let req: vibex_core::OperatorGetAgentQuotasToolRequest = parse_args(args)?;
                if let Some(agent_id) = req.agent_id {
                    check_agent_allowed(p, agent_id.as_str())?;
                    let quota = self
                        .port
                        .get_agent_quota(agent_id, req.force_refresh)
                        .await?;
                    to_json(quota)
                } else {
                    let mut list = self.port.list_all_agent_quotas(req.force_refresh).await?;
                    if !p.agent_allowlist.is_empty() {
                        list.items
                            .retain(|item| p.allows_agent(item.agent_id.as_str()));
                    }
                    to_json(list)
                }
            }
            MANAGE_APP_UPDATE => {
                let req: vibex_core::OperatorManageAppUpdateToolRequest = parse_args(args)?;
                self.port.manage_app_update(ctx, req).await
            }
            GET_PREFERENCES => {
                let req: vibex_core::OperatorGetPreferencesToolRequest = parse_args(args)?;
                self.port.get_preferences(req).await
            }
            UPDATE_PREFERENCES => {
                let req: vibex_core::OperatorUpdatePreferencesToolRequest = parse_args(args)?;
                let has_any_patch = req.timeline_display.is_some()
                    || req.desktop_behavior.is_some()
                    || req.session.is_some()
                    || req.composer.is_some()
                    || req.message_reactions_enabled.is_some()
                    || req.terminal_preferences.is_some()
                    || req.developer.is_some()
                    || req.network_proxy.is_some();
                if !has_any_patch {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "at least one preference field must be provided",
                    ));
                }
                if req.test_network_proxy && req.network_proxy.is_none() {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`networkProxy` must be provided when `testNetworkProxy` is true",
                    ));
                }
                self.port.update_preferences(ctx, req).await
            }
            EXPORT_DIAGNOSTICS => {
                let req: vibex_core::OperatorExportDiagnosticsToolRequest = parse_args(args)?;
                if let Some(limit) = req.record_limit
                    && !(1..=5000).contains(&limit)
                {
                    return Err(VibexError::validation(
                        "operator_invalid_arguments",
                        "`recordLimit` must be between 1 and 5000",
                    ));
                }
                if let Some(ref dest) = req.destination_path {
                    let trimmed = dest.trim();
                    if trimmed.is_empty() {
                        return Err(VibexError::validation(
                            "operator_invalid_arguments",
                            "`destinationPath` must not be empty",
                        ));
                    }
                    if !p.workspace_allowlist.is_empty() {
                        check_workspace_allowed(p, trimmed)?;
                    }
                }
                self.port.export_diagnostics(ctx, req).await
            }
            other => Err(VibexError::validation(
                "operator_tool_unknown",
                format!("unknown operator tool `{other}`"),
            )),
        }
    }

    async fn ensure_sidebar_folder_allowed(
        &self,
        principal: &OperatorPrincipal,
        folder_id: &str,
    ) -> VibexResult<()> {
        if principal.workspace_allowlist.is_empty() {
            return Ok(());
        }
        let snapshot = self.port.sidebar_organization().await?;
        if let Some(folder) = snapshot.folders.iter().find(|f| f.id == folder_id)
            && let Some(ref ws_id) = folder.workspace_id
            && let Ok(parsed_ws) = WorkspaceId::parse(ws_id.clone())
        {
            self.ensure_workspace_id_allowed(principal, &parsed_ws)
                .await?;
        }
        Ok(())
    }

    async fn filter_sidebar_organization(
        &self,
        principal: &OperatorPrincipal,
        mut snapshot: RemoteSidebarOrganizationSnapshot,
    ) -> VibexResult<RemoteSidebarOrganizationSnapshot> {
        if principal.workspace_allowlist.is_empty() && principal.agent_allowlist.is_empty() {
            return Ok(snapshot);
        }
        let sessions = self.port.list_sessions(true, None).await?;
        let allowed_session_ids: HashSet<String> = sessions
            .into_iter()
            .filter(|s| check_session_allowed(principal, s).is_ok())
            .map(|s| s.id.to_string())
            .collect();
        let allowed_workspace_ids: HashSet<String> = if principal.workspace_allowlist.is_empty() {
            HashSet::new()
        } else {
            self.port
                .list_workspaces()
                .await?
                .into_iter()
                .filter(|w| principal.allows_workspace(&w.root_path))
                .map(|w| w.id.to_string())
                .collect()
        };

        snapshot
            .pinned_session_ids
            .retain(|sid| allowed_session_ids.contains(sid));
        snapshot
            .session_order
            .retain(|sid| allowed_session_ids.contains(sid));
        if !principal.workspace_allowlist.is_empty() {
            snapshot.folders.retain(|folder| {
                folder
                    .workspace_id
                    .as_ref()
                    .is_none_or(|ws_id| allowed_workspace_ids.contains(ws_id))
            });
            snapshot
                .groups
                .retain(|group| allowed_workspace_ids.contains(&group.workspace_id));
        }
        for group in &mut snapshot.groups {
            group
                .member_session_ids
                .retain(|sid| allowed_session_ids.contains(sid));
        }
        let allowed_folder_ids: HashSet<String> =
            snapshot.folders.iter().map(|f| f.id.clone()).collect();
        let allowed_group_ids: HashSet<String> =
            snapshot.groups.iter().map(|g| g.id.clone()).collect();
        snapshot
            .placements
            .retain(|placement| match placement.item.kind {
                RemoteSidebarItemKind::Session => allowed_session_ids.contains(&placement.item.id),
                RemoteSidebarItemKind::Folder => allowed_folder_ids.contains(&placement.item.id),
                RemoteSidebarItemKind::Group => allowed_group_ids.contains(&placement.item.id),
                RemoteSidebarItemKind::Project => true,
            });
        Ok(snapshot)
    }

    async fn ensure_mention_allowed(
        &self,
        principal: &OperatorPrincipal,
        mention: &vibex_core::VibexUseMention,
    ) -> VibexResult<()> {
        if principal.workspace_allowlist.is_empty() && principal.agent_allowlist.is_empty() {
            return Ok(());
        }
        if mention.reference.kind == vibex_core::VibexUseResourceKind::Session
            && let Ok(sid) = VibexSessionId::parse(mention.reference.id.clone())
        {
            self.ensure_session_allowed(principal, &sid).await?;
        }
        Ok(())
    }

    async fn filter_pending_approvals(
        &self,
        principal: &OperatorPrincipal,
        raw: OperatorPendingApprovalsResponse,
    ) -> VibexResult<OperatorPendingApprovalsResponse> {
        if principal.workspace_allowlist.is_empty() && principal.agent_allowlist.is_empty() {
            return Ok(raw);
        }
        let mut session_cache: HashMap<VibexSessionId, bool> = HashMap::new();
        let mut permissions = Vec::new();
        for perm in raw.permissions {
            let ok = if let Some(&cached) = session_cache.get(&perm.session_id) {
                cached
            } else {
                let allowed = self
                    .ensure_session_allowed(principal, &perm.session_id)
                    .await
                    .is_ok();
                session_cache.insert(perm.session_id.clone(), allowed);
                allowed
            };
            if ok {
                permissions.push(perm);
            }
        }
        let mut elicitations = Vec::new();
        for el in raw.elicitations {
            let ok = if let Some(&cached) = session_cache.get(&el.session_id) {
                cached
            } else {
                let allowed = self
                    .ensure_session_allowed(principal, &el.session_id)
                    .await
                    .is_ok();
                session_cache.insert(el.session_id.clone(), allowed);
                allowed
            };
            if ok {
                elicitations.push(el);
            }
        }
        Ok(OperatorPendingApprovalsResponse {
            permissions,
            elicitations,
        })
    }
}

fn check_workspace_allowed(principal: &OperatorPrincipal, workspace_root: &str) -> VibexResult<()> {
    if !principal.allows_workspace(workspace_root) {
        return Err(VibexError::permission(
            "operator_workspace_denied",
            format!("workspace `{workspace_root}` is outside this operator's workspaceAllowlist"),
        ));
    }
    Ok(())
}

fn check_agent_allowed(principal: &OperatorPrincipal, agent_id: &str) -> VibexResult<()> {
    if !principal.allows_agent(agent_id) {
        return Err(VibexError::permission(
            "operator_agent_denied",
            format!("agent `{agent_id}` is outside this operator's agentAllowlist"),
        ));
    }
    Ok(())
}

fn check_session_allowed(principal: &OperatorPrincipal, session: &AgentSession) -> VibexResult<()> {
    check_workspace_allowed(principal, &session.workspace_root)?;
    check_agent_allowed(principal, session.agent_id.as_str())
}

fn check_graph_allowed(principal: &OperatorPrincipal, graph: &AutomationGraph) -> VibexResult<()> {
    check_workspace_allowed(principal, &graph.workspace_root)?;
    if let Some(kind) = graph.provider_kind {
        check_agent_allowed(principal, agent_id_for_provider_kind(kind).as_str())?;
    }
    Ok(())
}

fn check_scheduled_task_allowed(
    principal: &OperatorPrincipal,
    task: &ScheduledTask,
) -> VibexResult<()> {
    check_workspace_allowed(principal, &task.workspace_root)?;
    check_agent_allowed(
        principal,
        agent_id_for_provider_kind(task.provider_kind).as_str(),
    )
}

fn parse_args<T: DeserializeOwned>(args: serde_json::Value) -> VibexResult<T> {
    serde_json::from_value(args).map_err(|err| {
        VibexError::validation(
            "operator_invalid_arguments",
            format!("invalid tool arguments: {err}"),
        )
    })
}

fn to_json<T: Serialize>(value: T) -> VibexResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|err| {
        VibexError::storage(
            "operator_response_serialize_failed",
            format!("failed to serialize tool response: {err}"),
        )
    })
}

fn err_outcome(err: &VibexError) -> OperatorAuditOutcome {
    match err.category {
        ErrorCategory::Permission => OperatorAuditOutcome::Denied,
        _ => OperatorAuditOutcome::Error,
    }
}

fn extract_idempotency_key(args: &serde_json::Value) -> Option<String> {
    args.get("idempotencyKey")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            args.get("send")
                .and_then(|s| s.get("idempotencyKey"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
}

fn extract_session_id_hint(args: &serde_json::Value) -> Option<VibexSessionId> {
    let candidates = [
        args.get("sessionId").and_then(|v| v.as_str()),
        args.get("fetch")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("send")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("continueTurn")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("fork")
            .and_then(|o| o.get("sourceSessionId"))
            .and_then(|v| v.as_str()),
        args.get("rename")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("delegate")
            .and_then(|o| o.get("parentSessionId"))
            .and_then(|v| v.as_str()),
        args.get("snapshot")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("control")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("goal")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("ack")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
        args.get("resolve")
            .and_then(|o| o.get("sessionId"))
            .and_then(|v| v.as_str()),
    ];
    for candidate in candidates.into_iter().flatten() {
        if let Ok(parsed) = VibexSessionId::parse(candidate.to_string()) {
            return Some(parsed);
        }
    }
    None
}

struct ResolvedAttachmentSource {
    label: String,
    mime_type_hint: Option<String>,
    uri: String,
}

fn extract_timeline_attachment_source(
    item: &TimelineItem,
    attachment_index: usize,
) -> VibexResult<ResolvedAttachmentSource> {
    match &item.payload {
        TimelinePayload::UserMessage(payload) => {
            let attachment = payload.attachments.get(attachment_index).ok_or_else(|| {
                VibexError::validation(
                    "operator_attachment_not_found",
                    format!(
                        "user message at sequence {} has {} attachment(s); index {} is out of range",
                        item.sequence,
                        payload.attachments.len(),
                        attachment_index
                    ),
                )
            })?;
            let uri = attachment
                .uri
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    VibexError::validation(
                        "operator_attachment_uri_missing",
                        format!(
                            "attachment {} at sequence {} has no stored URI or local file reference",
                            attachment_index, item.sequence
                        ),
                    )
                })?
                .to_string();
            Ok(ResolvedAttachmentSource {
                label: attachment.display_label().to_string(),
                mime_type_hint: attachment
                    .mime_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string),
                uri,
            })
        }
        TimelinePayload::ImageGeneration(payload) => {
            if attachment_index != 0 {
                return Err(VibexError::validation(
                    "operator_attachment_not_found",
                    format!(
                        "image generation item at sequence {} only has attachment index 0",
                        item.sequence
                    ),
                ));
            }
            let uri = payload
                .image_reference
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    VibexError::validation(
                        "operator_attachment_uri_missing",
                        format!(
                            "image generation item at sequence {} has no image reference",
                            item.sequence
                        ),
                    )
                })?
                .to_string();
            let label = if payload.summary.trim().is_empty() {
                "generated-image".to_string()
            } else {
                payload.summary.trim().to_string()
            };
            Ok(ResolvedAttachmentSource {
                label,
                mime_type_hint: payload
                    .mime_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string),
                uri,
            })
        }
        _ => Err(VibexError::validation(
            "operator_attachment_unsupported_item",
            format!(
                "timeline item at sequence {} does not carry readable attachments",
                item.sequence
            ),
        )),
    }
}

async fn read_timeline_attachment_content(
    item: &TimelineItem,
    req: &OperatorReadTimelineAttachmentToolRequest,
) -> VibexResult<OperatorTimelineAttachmentContent> {
    let source = extract_timeline_attachment_source(item, req.attachment_index)?;
    let max_bytes = req
        .max_bytes
        .unwrap_or(DEFAULT_ATTACHMENT_MAX_BYTES)
        .clamp(1, HARD_ATTACHMENT_MAX_BYTES);

    let (bytes, size_bytes, truncated, mime_type) =
        read_attachment_bytes(&source.uri, source.mime_type_hint.as_deref(), max_bytes).await?;

    let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let data_uri = (!truncated).then(|| format!("data:{mime_type};base64,{data_base64}"));
    let text_content = if req.include_text
        && !truncated
        && bytes.len() <= MAX_TEXT_DECODE_BYTES
        && is_text_like_mime(&mime_type)
    {
        std::str::from_utf8(&bytes).ok().map(str::to_string)
    } else {
        None
    };

    Ok(OperatorTimelineAttachmentContent {
        session_id: req.session_id.clone(),
        sequence: req.sequence,
        attachment_index: req.attachment_index,
        label: source.label,
        mime_type,
        size_bytes,
        truncated,
        data_base64,
        data_uri,
        text_content,
    })
}

async fn inline_page_attachments(page: &mut TimelinePage) {
    let mut total_inlined_bytes: usize = 0;
    for item in &mut page.items {
        match &mut item.payload {
            TimelinePayload::UserMessage(payload) => {
                for attachment in &mut payload.attachments {
                    let Some(uri) = attachment.uri.as_deref().map(str::trim) else {
                        continue;
                    };
                    if uri.is_empty() || uri.starts_with("data:") {
                        continue;
                    }
                    let remaining =
                        INLINE_ATTACHMENTS_TOTAL_MAX_BYTES.saturating_sub(total_inlined_bytes);
                    let limit = INLINE_ATTACHMENT_PER_ITEM_MAX_BYTES.min(remaining);
                    if limit == 0 {
                        break;
                    }
                    if let Ok((bytes, size_bytes, truncated, mime_type)) =
                        read_attachment_bytes(uri, attachment.mime_type.as_deref(), limit).await
                        && !truncated
                        && size_bytes <= limit as u64
                    {
                        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        attachment.uri = Some(format!("data:{mime_type};base64,{encoded}"));
                        if attachment.mime_type.is_none() {
                            attachment.mime_type = Some(mime_type);
                        }
                        total_inlined_bytes = total_inlined_bytes.saturating_add(bytes.len());
                    }
                }
            }
            TimelinePayload::ImageGeneration(payload) => {
                let Some(uri) = payload.image_reference.as_deref().map(str::trim) else {
                    continue;
                };
                if uri.is_empty() || uri.starts_with("data:") {
                    continue;
                }
                let remaining =
                    INLINE_ATTACHMENTS_TOTAL_MAX_BYTES.saturating_sub(total_inlined_bytes);
                let limit = INLINE_ATTACHMENT_PER_ITEM_MAX_BYTES.min(remaining);
                if limit == 0 {
                    break;
                }
                if let Ok((bytes, size_bytes, truncated, mime_type)) =
                    read_attachment_bytes(uri, payload.mime_type.as_deref(), limit).await
                    && !truncated
                    && size_bytes <= limit as u64
                {
                    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    payload.image_reference = Some(format!("data:{mime_type};base64,{encoded}"));
                    if payload.mime_type.is_none() {
                        payload.mime_type = Some(mime_type);
                    }
                    total_inlined_bytes = total_inlined_bytes.saturating_add(bytes.len());
                }
            }
            _ => {}
        }
    }
}

/// Upper ceiling on raw encoded bytes accepted for a `data:` URI payload so
/// malformed or hostile URIs cannot consume unbounded CPU or memory.
const MAX_DATA_URI_ENCODED_BYTES: usize = 64 * 1024 * 1024;

async fn read_attachment_bytes(
    uri: &str,
    mime_type_hint: Option<&str>,
    max_bytes: usize,
) -> VibexResult<(Vec<u8>, u64, bool, String)> {
    let trimmed = uri.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        let Some((header, data_part)) = rest.split_once(',') else {
            return Err(VibexError::validation(
                "operator_attachment_data_uri_invalid",
                "malformed data: URI on timeline attachment",
            ));
        };
        let mut header_parts = header.split(';');
        let data_mime = header_parts
            .next()
            .map(str::trim)
            .filter(|part| !part.is_empty() && part.contains('/'));
        let is_base64 = header
            .split(';')
            .skip(1)
            .any(|token| token.trim().eq_ignore_ascii_case("base64"));

        let (bytes, total_size, truncated) = if is_base64 {
            decode_base64_bounded(data_part, max_bytes)?
        } else {
            percent_decode_bytes_bounded(data_part, max_bytes)?
        };
        let mime_type = data_mime
            .or_else(|| mime_type_hint.map(str::trim).filter(|s| !s.is_empty()))
            .unwrap_or("application/octet-stream")
            .to_string();
        return Ok((bytes, total_size, truncated, mime_type));
    }

    let path = resolve_local_attachment_path(trimmed)?;
    match tokio::fs::metadata(&path).await {
        Ok(pre_meta) => {
            if !pre_meta.is_file() {
                return Err(VibexError::validation(
                    "operator_attachment_not_file",
                    format!(
                        "attachment reference `{}` is not a regular file",
                        path.display()
                    ),
                ));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(VibexError::validation(
                "operator_attachment_file_missing",
                format!(
                    "attachment file `{}` could not be read: {err}",
                    path.display()
                ),
            ));
        }
        Err(_) => {}
    }
    let file = tokio::fs::File::open(&path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound || !path.exists() {
            VibexError::validation(
                "operator_attachment_file_missing",
                format!(
                    "attachment file `{}` could not be read: {err}",
                    path.display()
                ),
            )
        } else if std::fs::metadata(&path).is_ok_and(|meta| !meta.is_file()) {
            VibexError::validation(
                "operator_attachment_not_file",
                format!(
                    "attachment reference `{}` is not a regular file",
                    path.display()
                ),
            )
        } else {
            VibexError::storage(
                "operator_attachment_read_failed",
                format!("failed to open attachment file `{}`: {err}", path.display()),
            )
        }
    })?;
    let metadata = file.metadata().await.map_err(|err| {
        VibexError::storage(
            "operator_attachment_read_failed",
            format!(
                "failed to inspect attachment file `{}`: {err}",
                path.display()
            ),
        )
    })?;
    if !metadata.is_file() {
        return Err(VibexError::validation(
            "operator_attachment_not_file",
            format!(
                "attachment reference `{}` is not a regular file",
                path.display()
            ),
        ));
    }
    let reported_size = metadata.len();
    let read_cap = (max_bytes as u64).saturating_add(1);
    let mut bytes = Vec::with_capacity((reported_size as usize).min(max_bytes));
    file.take(read_cap)
        .read_to_end(&mut bytes)
        .await
        .map_err(|err| {
            VibexError::storage(
                "operator_attachment_read_failed",
                format!("failed to read attachment file `{}`: {err}", path.display()),
            )
        })?;
    let (truncated, total_size) = if bytes.len() > max_bytes {
        bytes.truncate(max_bytes);
        (
            true,
            reported_size.max((max_bytes as u64).saturating_add(1)),
        )
    } else {
        (false, bytes.len() as u64)
    };
    let mime_type = mime_type_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| infer_mime_from_path(&path))
        .unwrap_or("application/octet-stream")
        .to_string();
    Ok((bytes, total_size, truncated, mime_type))
}

fn decode_base64_bounded(input: &str, max_bytes: usize) -> VibexResult<(Vec<u8>, u64, bool)> {
    if input.len() > MAX_DATA_URI_ENCODED_BYTES {
        return Err(VibexError::validation(
            "operator_attachment_data_uri_invalid",
            format!(
                "attachment data URI payload exceeds maximum encoded size of {MAX_DATA_URI_ENCODED_BYTES} bytes"
            ),
        ));
    }
    let initial_cap = ((input.len() / 4).saturating_mul(3)).min(max_bytes);
    let mut out = Vec::with_capacity(initial_cap);
    let mut total_size: u64 = 0;
    let mut truncated = false;

    let mut chunk_in = [0u8; 4096];
    let mut chunk_len = 0usize;
    let mut chunk_out = [0u8; 4096];
    let mut saw_padding = false;

    let flush_chunk = |in_buf: &[u8],
                       out_buf: &mut [u8],
                       out: &mut Vec<u8>,
                       total_size: &mut u64,
                       truncated: &mut bool,
                       saw_padding: &mut bool|
     -> VibexResult<()> {
        if in_buf.is_empty() {
            return Ok(());
        }
        let written = base64::engine::general_purpose::STANDARD
            .decode_slice(in_buf, out_buf)
            .map_err(|err| {
                VibexError::validation(
                    "operator_attachment_data_uri_invalid",
                    format!("invalid base64 payload in attachment data URI: {err}"),
                )
            })?;
        if in_buf.last() == Some(&b'=') {
            *saw_padding = true;
        }
        *total_size = total_size.saturating_add(written as u64);
        if out.len() < max_bytes {
            let remaining = max_bytes - out.len();
            let take = remaining.min(written);
            out.extend_from_slice(&out_buf[..take]);
            if written > take {
                *truncated = true;
            }
        } else if written > 0 {
            *truncated = true;
        }
        Ok(())
    };

    for &byte in input.as_bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if saw_padding {
            return Err(VibexError::validation(
                "operator_attachment_data_uri_invalid",
                "invalid base64 payload in attachment data URI: trailing data after padding",
            ));
        }
        chunk_in[chunk_len] = byte;
        chunk_len += 1;
        if chunk_len == chunk_in.len() {
            flush_chunk(
                &chunk_in[..chunk_len],
                &mut chunk_out,
                &mut out,
                &mut total_size,
                &mut truncated,
                &mut saw_padding,
            )?;
            chunk_len = 0;
        }
    }
    flush_chunk(
        &chunk_in[..chunk_len],
        &mut chunk_out,
        &mut out,
        &mut total_size,
        &mut truncated,
        &mut saw_padding,
    )?;

    Ok((out, total_size, truncated))
}

fn resolve_local_attachment_path(uri: &str) -> VibexResult<PathBuf> {
    if vibex_core::is_file_uri(uri) {
        if let Some(path) = vibex_core::local_path_from_file_uri(uri)
            && path.is_absolute()
        {
            return Ok(path);
        }
        return Err(VibexError::validation(
            "operator_attachment_uri_unsupported",
            format!("attachment file URI `{uri}` did not resolve to an absolute path"),
        ));
    }
    if let Some((scheme, _)) = uri.split_once("://")
        && !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
    {
        return Err(VibexError::validation(
            "operator_attachment_uri_unsupported",
            format!("unsupported attachment URI scheme `{scheme}://`"),
        ));
    }
    let path = PathBuf::from(uri);
    if !path.is_absolute() {
        return Err(VibexError::validation(
            "operator_attachment_uri_unsupported",
            "attachment reference must be a data: URI, file:// URI, or absolute local path",
        ));
    }
    Ok(path)
}

fn percent_decode_bytes_bounded(
    input: &str,
    max_bytes: usize,
) -> VibexResult<(Vec<u8>, u64, bool)> {
    if input.len() > MAX_DATA_URI_ENCODED_BYTES {
        return Err(VibexError::validation(
            "operator_attachment_data_uri_invalid",
            format!(
                "attachment data URI payload exceeds maximum encoded size of {MAX_DATA_URI_ENCODED_BYTES} bytes"
            ),
        ));
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(max_bytes));
    let mut total_size: u64 = 0;
    let mut truncated = false;
    let mut i = 0;
    while i < bytes.len() {
        let decoded = if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            i += 3;
            (hi << 4) | lo
        } else {
            let b = bytes[i];
            i += 1;
            b
        };
        total_size = total_size.saturating_add(1);
        if out.len() < max_bytes {
            out.push(decoded);
        } else {
            truncated = true;
        }
    }
    Ok((out, total_size, truncated))
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn infer_mime_from_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "avif" => Some("image/avif"),
        "pdf" => Some("application/pdf"),
        "json" => Some("application/json"),
        "md" | "markdown" => Some("text/markdown"),
        "txt" | "log" => Some("text/plain"),
        "csv" => Some("text/csv"),
        "xml" => Some("application/xml"),
        "html" | "htm" => Some("text/html"),
        "css" => Some("text/css"),
        "js" | "mjs" | "cjs" => Some("application/javascript"),
        "ts" | "tsx" => Some("application/typescript"),
        "rs" => Some("text/x-rust"),
        "py" => Some("text/x-python"),
        "toml" => Some("application/toml"),
        "yaml" | "yml" => Some("application/yaml"),
        "sh" | "bash" => Some("application/x-sh"),
        "sql" => Some("application/sql"),
        _ => None,
    }
}

fn is_text_like_mime(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    lower.starts_with("text/")
        || matches!(
            lower.as_str(),
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/typescript"
                | "application/yaml"
                | "application/x-yaml"
                | "application/toml"
                | "application/sql"
                | "application/x-sh"
                | "image/svg+xml"
        )
}

fn build_session_message_queue_state(
    snapshot: &RemoteSidebarOrganizationSnapshot,
    session_id: &VibexSessionId,
) -> OperatorSessionMessageQueueState {
    let sid_str = session_id.as_str();
    let items: Vec<OperatorMessageQueueItem> = snapshot
        .queued_sends
        .iter()
        .filter(|entry| entry.session_id == sid_str)
        .enumerate()
        .map(|(index, entry)| OperatorMessageQueueItem {
            message_id: entry.message_id,
            session_id: session_id.clone(),
            position: index + 1,
            text: entry.text.clone(),
            attachments: entry.attachments.clone(),
            mentions: entry.mentions.clone(),
            delivery_kind: if entry.scheduled_at_ms.is_some() {
                OperatorQueuedMessageDeliveryKind::Scheduled
            } else {
                OperatorQueuedMessageDeliveryKind::AfterTurn
            },
            scheduled_at_ms: entry.scheduled_at_ms,
            desired_runtime: entry.desired_runtime.clone(),
        })
        .collect();
    let paused = snapshot
        .paused_queue_session_ids
        .iter()
        .any(|id| id == sid_str);
    let manual_mode = snapshot
        .manual_queue_session_ids
        .iter()
        .any(|id| id == sid_str);
    OperatorSessionMessageQueueState {
        session_id: session_id.clone(),
        paused,
        manual_mode,
        items,
    }
}

fn build_session_scheduled_messages(
    snapshot: &RemoteSidebarOrganizationSnapshot,
    session_id: &VibexSessionId,
) -> Vec<OperatorScheduledMessageItem> {
    let sid_str = session_id.as_str();
    snapshot
        .queued_sends
        .iter()
        .filter(|entry| entry.session_id == sid_str)
        .enumerate()
        .filter_map(|(index, entry)| {
            let scheduled_at_ms = entry.scheduled_at_ms?;
            Some(OperatorScheduledMessageItem {
                message_id: entry.message_id,
                session_id: session_id.clone(),
                queue_position: index + 1,
                text: entry.text.clone(),
                attachments: entry.attachments.clone(),
                mentions: entry.mentions.clone(),
                scheduled_at_ms,
                desired_runtime: entry.desired_runtime.clone(),
            })
        })
        .collect()
}

fn find_scheduled_message(
    snapshot: &RemoteSidebarOrganizationSnapshot,
    session_id: &VibexSessionId,
    message_id: u64,
) -> Option<OperatorScheduledMessageItem> {
    build_session_scheduled_messages(snapshot, session_id)
        .into_iter()
        .find(|item| item.message_id == message_id)
}

#[cfg(test)]
mod attachment_and_endpoint_tests {
    use super::*;

    #[test]
    fn endpoint_state_recovers_from_poisoned_rwlock() {
        let (dir, service) = crate::tests::sample_test_service("endpoint_poison");
        service.set_bound_endpoint(Some("http://127.0.0.1:9999".to_string()));
        let svc_poison = Arc::clone(&service);
        let _ = std::thread::spawn(move || {
            let _guard = svc_poison.endpoint_state.write().unwrap();
            panic!("poison endpoint_state");
        })
        .join();
        assert!(service.endpoint_state.is_poisoned());

        assert_eq!(
            service.bound_endpoint().as_deref(),
            Some("http://127.0.0.1:9999")
        );
        service.set_bound_endpoint(Some("http://127.0.0.1:8888".to_string()));
        assert_eq!(
            service.bound_endpoint().as_deref(),
            Some("http://127.0.0.1:8888")
        );
        service.set_bound_endpoint(None);
        assert_eq!(service.bound_endpoint(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn read_attachment_bytes_handles_truncation_non_regular_files_and_streaming_data_uris() {
        let root = std::env::temp_dir().join(format!(
            "vibex-operator-att-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();

        // 1. Local file truncation verified via take(max_bytes + 1).
        let sample = root.join("payload.txt");
        let content = b"0123456789abcdef0123456789abcdef";
        std::fs::write(&sample, content).unwrap();
        let (bytes, total, truncated, mime) =
            read_attachment_bytes(sample.to_str().unwrap(), None, 10)
                .await
                .expect("read truncated file");
        assert_eq!(bytes, b"0123456789");
        assert_eq!(total, content.len() as u64);
        assert!(truncated);
        assert_eq!(mime, "text/plain");

        // Exact fit is not truncated.
        let (full_bytes, full_total, full_truncated, _) =
            read_attachment_bytes(sample.to_str().unwrap(), None, content.len())
                .await
                .expect("read exact file");
        assert_eq!(full_bytes, content);
        assert_eq!(full_total, content.len() as u64);
        assert!(!full_truncated);

        // 2. Zero-reported pseudo-file (e.g., /proc/version on Linux) accurately detects truncation.
        #[cfg(target_os = "linux")]
        if std::path::Path::new("/proc/version").exists() {
            let (proc_bytes, proc_total, proc_truncated, _) =
                read_attachment_bytes("/proc/version", Some("text/plain"), 8)
                    .await
                    .expect("read /proc/version");
            assert_eq!(proc_bytes.len(), 8);
            assert!(
                proc_truncated,
                "pseudo-file with metadata.len()==0 must still report truncated=true"
            );
            assert!(proc_total >= 9);
        }

        // 3. Non-regular files (directories and devices) are rejected on the open handle.
        let dir_err = read_attachment_bytes(root.to_str().unwrap(), None, 64)
            .await
            .expect_err("directory must be rejected");
        assert_eq!(dir_err.code, "operator_attachment_not_file");

        #[cfg(unix)]
        {
            let dev_err = read_attachment_bytes("/dev/null", None, 64)
                .await
                .expect_err("character device must be rejected");
            assert_eq!(dev_err.code, "operator_attachment_not_file");
        }

        // 4. Missing file maps to operator_attachment_file_missing.
        let missing = root.join("does-not-exist.bin");
        let missing_err = read_attachment_bytes(missing.to_str().unwrap(), None, 64)
            .await
            .expect_err("missing file must fail");
        assert_eq!(missing_err.code, "operator_attachment_file_missing");

        // 5. Multi-chunk base64 data: URI with whitespace decodes boundedly with exact total_size.
        let raw_payload: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&raw_payload);
        let spaced = format!("{}\n  {}", &encoded[..5000], &encoded[5000..]);
        let data_uri = format!("data:application/octet-stream;base64,{spaced}");
        let (b64_bytes, b64_total, b64_truncated, b64_mime) =
            read_attachment_bytes(&data_uri, None, 128)
                .await
                .expect("read bounded base64 data URI");
        assert_eq!(b64_bytes, &raw_payload[..128]);
        assert_eq!(b64_total, raw_payload.len() as u64);
        assert!(b64_truncated);
        assert_eq!(b64_mime, "application/octet-stream");

        // Trailing data after base64 padding is rejected.
        let bad_b64 = "data:text/plain;base64,YQ==AAAA";
        let bad_err = read_attachment_bytes(bad_b64, None, 64)
            .await
            .expect_err("trailing bytes after padding must fail");
        assert_eq!(bad_err.code, "operator_attachment_data_uri_invalid");

        // 6. Percent-encoded data: URI respects max_bytes without full allocation.
        let pct_uri = "data:text/plain,Hello%20World%21%20Extra";
        let (pct_bytes, pct_total, pct_truncated, pct_mime) =
            read_attachment_bytes(pct_uri, None, 5)
                .await
                .expect("read bounded percent data URI");
        assert_eq!(pct_bytes, b"Hello");
        assert_eq!(pct_total, 18);
        assert!(pct_truncated);
        assert_eq!(pct_mime, "text/plain");

        let _ = std::fs::remove_dir_all(&root);
    }
}
