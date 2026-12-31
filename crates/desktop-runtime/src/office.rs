//! Runtime composition for the authoritative Office document engine and its
//! built-in loopback `Office` MCP server (`OFFICE_MCP_SERVER_ID = "Office"`).
//!
//! Coordinates shared `(workspace_id, canonical_path)` sessions between
//! desktop/mobile/remote workbench clients (`OfficeBackend`) and Project Agent
//! or Bot turns, enforcing workspace/Bot-home path confinement and
//! timeline-backed `FileWrite` approval cards before unreviewed direct edits
//! overwrite existing user files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Mutex;
use vibex_agent::OfficeMcpToolConfig;
use vibex_core::{
    PermissionActionDetail, PermissionRequest, PermissionRequestStatus, PermissionResolution,
    PermissionResponseKind, PermissionRiskCategory, ProjectId, RequestId, VibexError, VibexResult,
    VibexSessionId, WorkspaceId, unix_timestamp_ms,
};
use vibex_db::{BotRepository, DbConnectionPool, PermissionRepository, WorkspaceRepository};
use vibex_office::{
    OfficeFontConfig, OfficeMcpEndpoint, OfficeMcpHandler, OfficeMcpHost, OfficeMcpSession,
    OfficeOverwriteDecision, OfficeService,
};

use crate::AgentHandle;

const OFFICE_APPROVAL_TTL_MS: i64 = 120_000;
const OFFICE_APPROVAL_POLL_MS: u64 = 250;

pub struct OfficeRuntime {
    service: Arc<OfficeService>,
    capability_token: String,
    agent: AgentHandle,
    db_pool: DbConnectionPool,
    endpoint: Mutex<Option<OfficeMcpEndpoint>>,
    endpoint_url: Mutex<Option<String>>,
    always_allow_sessions: StdMutex<HashSet<String>>,
}

impl OfficeRuntime {
    pub fn new(home_dir: PathBuf, db_pool: DbConnectionPool, agent: AgentHandle) -> Arc<Self> {
        let resolver_pool = db_pool.clone();
        let workspace_resolver: vibex_office::WorkspaceRootResolver =
            Arc::new(move |workspace_id: &WorkspaceId| {
                let conn = resolver_pool.open().ok()?;
                let (_, workspace) = WorkspaceRepository::get(&conn, workspace_id).ok()??;
                Some(PathBuf::from(workspace.root_path))
            });
        let font_config = OfficeFontConfig {
            vibex_home: Some(home_dir),
            ..OfficeFontConfig::default()
        };
        let service = Arc::new(OfficeService::new(font_config, Some(workspace_resolver)));
        let capability_token = format!(
            "ocap_{}_{}",
            RequestId::new().as_str().replace('-', ""),
            RequestId::new().as_str().replace('-', "")
        );
        Arc::new(Self {
            service,
            capability_token,
            agent,
            db_pool,
            endpoint: Mutex::new(None),
            endpoint_url: Mutex::new(None),
            always_allow_sessions: StdMutex::new(HashSet::new()),
        })
    }

    pub fn service(&self) -> &Arc<OfficeService> {
        &self.service
    }

    pub fn capability_token(&self) -> &str {
        &self.capability_token
    }

    pub async fn endpoint_url(&self) -> Option<String> {
        self.endpoint_url.lock().await.clone()
    }

    pub async fn start(self: &Arc<Self>, sidecar_command: Option<PathBuf>) -> VibexResult<String> {
        if let Some(existing) = self.endpoint_url.lock().await.clone() {
            return Ok(existing);
        }
        let host: Arc<dyn OfficeMcpHost> = Arc::new(OfficeRuntimeHost {
            runtime: Arc::clone(self),
        });
        let handler =
            Arc::new(OfficeMcpHandler::new(Arc::clone(&self.service)).with_host(Arc::clone(&host)));
        let bound = OfficeMcpEndpoint::start(handler, host).await?;
        let url = bound.url();
        *self.endpoint.lock().await = Some(bound);
        *self.endpoint_url.lock().await = Some(url.clone());

        self.agent
            .manager()
            .install_office_mcp_tool(OfficeMcpToolConfig {
                command: sidecar_command,
                endpoint: url.clone(),
                capability_token: self.capability_token.clone(),
            })?;
        Ok(url)
    }

    pub async fn shutdown(&self) {
        if let Some(endpoint) = self.endpoint.lock().await.take() {
            endpoint.stop();
        }
        self.endpoint_url.lock().await.take();
    }

    fn session_has_always_allow(&self, session_id: &str) -> bool {
        self.always_allow_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(session_id)
    }

    fn remember_always_allow(&self, session_id: &str) {
        self.always_allow_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session_id.to_owned());
    }

    async fn resolution_was_always_allow(&self, request_id: &RequestId) -> bool {
        let db_pool = self.db_pool.clone();
        let request_id = request_id.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(conn) = db_pool.open() else {
                return false;
            };
            let Ok(mut stmt) = conn.prepare_cached(
                "SELECT resolution_json FROM permission_requests WHERE request_id = ?1",
            ) else {
                return false;
            };
            let Ok(raw) =
                stmt.query_row([request_id.as_str()], |row| row.get::<_, Option<String>>(0))
            else {
                return false;
            };
            raw.as_deref().is_some_and(|json| {
                serde_json::from_str::<PermissionResolution>(json)
                    .map(|res| res.response == PermissionResponseKind::AlwaysAllowForSession)
                    .unwrap_or_else(|_| json.contains("always_allow"))
            })
        })
        .await
        .unwrap_or(false)
    }
}

struct OfficeRuntimeHost {
    runtime: Arc<OfficeRuntime>,
}

#[async_trait]
impl OfficeMcpHost for OfficeRuntimeHost {
    async fn resolve_token(&self, token: &str) -> Option<OfficeMcpSession> {
        let session_id =
            vibex_core::verify_office_mcp_session_token(&self.runtime.capability_token, token)?;
        let parsed = VibexSessionId::parse(&session_id).ok()?;
        let session = self
            .runtime
            .agent
            .manager()
            .get_session(&parsed)
            .await
            .ok()?;

        let db_pool = self.runtime.db_pool.clone();
        let session_clone = session.clone();
        tokio::task::spawn_blocking(move || {
            let conn = db_pool.open().ok()?;
            let (_, workspace) =
                WorkspaceRepository::get(&conn, &session_clone.workspace_id).ok()??;
            let mut allowed_roots = vec![PathBuf::from(&workspace.root_path)];
            let mut actor_label = session_clone.agent_id.to_string();

            if let Ok(bots) = BotRepository::list(&conn, false)
                && let Some(bot) = bots.into_iter().find(|bot| {
                    bot.home_session_id.as_ref() == Some(&session_clone.id)
                        || bot.home_workspace_id == session_clone.workspace_id
                })
            {
                actor_label = format!("{} (Bot)", bot.name);
                if !bot.allowed_project_ids.is_empty()
                    && let Ok(all_workspaces) = WorkspaceRepository::list(&conn)
                {
                    let allowed_projects: HashSet<ProjectId> =
                        bot.allowed_project_ids.into_iter().collect();
                    for (project, ws) in all_workspaces {
                        if allowed_projects.contains(&project.id) {
                            let candidate = PathBuf::from(ws.root_path);
                            if !allowed_roots.contains(&candidate) {
                                allowed_roots.push(candidate);
                            }
                        }
                    }
                }
            }

            Some(OfficeMcpSession {
                agent_session_id: session_clone.id,
                actor_label,
                workspace_id: Some(session_clone.workspace_id),
                allowed_roots,
                can_accept_proposals: false,
            })
        })
        .await
        .ok()
        .flatten()
    }

    async fn request_overwrite_approval(
        &self,
        session: &OfficeMcpSession,
        target_path: &Path,
        summary: &str,
    ) -> OfficeOverwriteDecision {
        if self
            .runtime
            .session_has_always_allow(session.agent_session_id.as_str())
        {
            return OfficeOverwriteDecision::Approve;
        }

        let target_display = target_path.to_string_lossy().into_owned();
        let file_label = target_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| target_display.clone());
        let requested_at_ms = unix_timestamp_ms();
        let req_id = RequestId::new();
        let permission = PermissionRequest {
            id: req_id.clone(),
            session_id: session.agent_session_id.clone(),
            project_id: None,
            workspace_id: session.workspace_id.clone(),
            provider_request_id: Some(format!("office:{}", req_id.as_str())),
            risk_category: PermissionRiskCategory::FileWrite,
            title: format!("Overwrite Office document {file_label}?"),
            details: vec![
                PermissionActionDetail {
                    label: "Path".to_string(),
                    value: target_display,
                },
                PermissionActionDetail {
                    label: "Summary".to_string(),
                    value: summary.to_string(),
                },
                PermissionActionDetail {
                    label: "Author".to_string(),
                    value: session.actor_label.clone(),
                },
            ],
            allowed_responses: vec![
                PermissionResponseKind::Approve,
                PermissionResponseKind::AlwaysAllowForSession,
                PermissionResponseKind::Deny,
            ],
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms,
            expires_at_ms: Some(requested_at_ms + OFFICE_APPROVAL_TTL_MS),
        };

        if let Err(error) = self
            .runtime
            .agent
            .manager()
            .record_permission_request(permission.clone())
            .await
        {
            tracing::warn!(
                target: "vibex_office",
                code = %error.code,
                "failed to record Office overwrite approval request"
            );
            return OfficeOverwriteDecision::Deny;
        }

        let db_pool = self.runtime.db_pool.clone();
        let deadline = requested_at_ms + OFFICE_APPROVAL_TTL_MS;
        loop {
            tokio::time::sleep(Duration::from_millis(OFFICE_APPROVAL_POLL_MS)).await;
            let resolved = tokio::task::spawn_blocking({
                let db_pool = db_pool.clone();
                let req_id = permission.id.clone();
                move || {
                    let conn = db_pool.open().ok()?;
                    PermissionRepository::get_request(&conn, &req_id).ok()?
                }
            })
            .await
            .ok()
            .flatten();

            match resolved.map(|r| r.status) {
                Some(PermissionRequestStatus::Approved) => {
                    if self
                        .runtime
                        .resolution_was_always_allow(&permission.id)
                        .await
                    {
                        self.runtime
                            .remember_always_allow(session.agent_session_id.as_str());
                    }
                    return OfficeOverwriteDecision::Approve;
                }
                Some(PermissionRequestStatus::Denied) | Some(PermissionRequestStatus::Expired) => {
                    return OfficeOverwriteDecision::Deny;
                }
                _ => {}
            }
            if unix_timestamp_ms() >= deadline {
                return OfficeOverwriteDecision::Deny;
            }
        }
    }
}

/// Authority-backed Office document engine RPC source for `RemoteGateway`.
pub struct OfficeSource {
    office: Arc<std::sync::OnceLock<Arc<OfficeRuntime>>>,
}

impl OfficeSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<OfficeRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                office: cell.clone(),
            },
            cell,
        )
    }

    fn runtime(&self) -> VibexResult<Arc<OfficeRuntime>> {
        self.office.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "office_unavailable",
                "Office document runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteOfficeSource for OfficeSource {
    async fn execute(
        &self,
        action: vibex_core::RemoteOfficeAction,
    ) -> VibexResult<serde_json::Value> {
        let runtime = self.runtime()?;
        runtime.service().execute_remote_action_async(action).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_runtime_starts_office_mcp_endpoint_and_gates_direct_overwrites_on_permission_card()
     {
        let home = tempfile::tempdir().expect("temp home");
        let ws_dir = home.path().join("project_ws");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let runtime =
            crate::DesktopRuntime::start(crate::DesktopRuntimeConfig::isolated_test(home.path()))
                .await
                .expect("start isolated runtime");

        let endpoint_url = runtime
            .office()
            .endpoint_url()
            .await
            .expect("OfficeRuntime loopback MCP endpoint started");
        let installed_tool = runtime
            .agent
            .manager()
            .office_mcp_tool()
            .expect("OfficeMcpToolConfig registered on AgentManager");
        assert_eq!(installed_tool.endpoint, endpoint_url);

        let connection = vibex_db::open_database(&runtime.config.database_path).expect("db");
        let (project, workspace) = vibex_db::WorkspaceRepository::ensure(
            &connection,
            &ws_dir,
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .expect("workspace");
        let now = unix_timestamp_ms();
        let agent_session = vibex_core::AgentSession {
            id: VibexSessionId::new(),
            title: "office runtime mcp test".to_string(),
            project_id: project.id,
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("claude").unwrap(),
            state: vibex_core::AgentSessionState::Idle,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        vibex_db::SessionRepository::insert(&connection, &agent_session).expect("insert session");
        drop(connection);

        let token = vibex_core::office_mcp_session_token(
            runtime.office().capability_token(),
            agent_session.id.as_str(),
        );
        let client = reqwest::Client::new();

        // 1. Create and save a brand-new DOCX inside the session's workspace (no prompt required).
        let create_resp: Value = client
            .post(&endpoint_url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "office_create",
                    "arguments": { "kind": "docx" }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let created_json: Value = serde_json::from_str(
            create_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let sid = created_json["sessionId"].as_str().unwrap().to_string();

        let save_new_resp: Value = client
            .post(&endpoint_url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "office_save",
                    "arguments": {
                        "session_id": sid,
                        "target_path": "brief.docx"
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_ne!(save_new_resp["result"]["isError"].as_bool(), Some(true));
        assert!(ws_dir.join("brief.docx").is_file());

        // 2. Direct edit on the now-existing file + office_save raises a FileWrite PermissionRequest!
        let snap_after_save: Value = serde_json::from_str(
            save_new_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let cur_ver = snap_after_save["docVersion"].as_str().unwrap().to_string();

        let edit_resp: Value = client
            .post(&endpoint_url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "office_edit",
                    "arguments": {
                        "session_id": sid,
                        "expect_version": cur_ver,
                        "operations": [
                            {
                                "op": "docx_replace_paragraph_text",
                                "paragraph_index": 0,
                                "text": "Direct overwrite requiring user approval"
                            }
                        ]
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_ne!(edit_resp["result"]["isError"].as_bool(), Some(true));

        let manager = runtime.agent.manager().clone();
        let db_path = runtime.config.database_path.clone();
        let session_id_for_approve = agent_session.id.clone();
        let approver = tokio::spawn(async move {
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let conn = vibex_db::open_database(&db_path).unwrap();
                let pending =
                    PermissionRepository::pending_for_session(&conn, &session_id_for_approve)
                        .unwrap_or_default();
                drop(conn);
                if let Some(req) = pending.first() {
                    assert_eq!(req.risk_category, PermissionRiskCategory::FileWrite);
                    manager
                        .resolve_permission(vibex_core::ResolvePermissionRequest {
                            session_id: session_id_for_approve.clone(),
                            request_id: req.id.clone(),
                            resolution: PermissionResolution {
                                request_id: req.id.clone(),
                                session_id: session_id_for_approve.clone(),
                                response: PermissionResponseKind::Approve,
                                responder_device_id: None,
                                provider_resolution_id: None,
                                note: None,
                                resolved_at_ms: unix_timestamp_ms(),
                                responder: None,
                            },
                        })
                        .await
                        .expect("approve office file write permission request");
                    return;
                }
            }
            panic!("Office overwrite PermissionRequest never appeared");
        });

        let overwrite_resp: Value = client
            .post(&endpoint_url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "office_save",
                    "arguments": { "session_id": sid }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        approver.await.unwrap();
        assert_ne!(
            overwrite_resp["result"]["isError"].as_bool(),
            Some(true),
            "approved overwrite save should succeed: {overwrite_resp}"
        );

        crate::DesktopRuntimeFacade::shutdown(runtime.as_ref())
            .await
            .expect("shutdown runtime");
    }
}
