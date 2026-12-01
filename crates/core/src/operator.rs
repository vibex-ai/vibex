//! Operator Access contracts: service principals, fine-grained scopes,
//! approval policy rules, durable event envelopes, audit records, and
//! unified tool descriptors + request/response DTOs.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent::{
    AgentGoalControlRequest, AgentSession, ContinueAgentTurnRequest, CreateAgentSessionRequest,
    FetchTimelineRequest, ForkAgentSessionRequest, MessageSubmissionState,
    RenameAgentSessionRequest, ResolveElicitationRequest, ResolvePermissionRequest,
    SendAgentMessageRequest,
};
use crate::automation_graph::{
    AutomationGraphCreateRequest, AutomationGraphListRequest, AutomationGraphUpdateRequest,
    AutomationRunCancelRequest, AutomationRunListRequest, AutomationRunStartRequest,
};
use crate::elicitation::{
    ElicitationAnswerValue, ElicitationRequest, ElicitationResolution, ElicitationResolutionAction,
};
use crate::file::{FileReadRequest, FileSearchRequest, FileTreeRequest, FileWriteRequest};
use crate::git::{GitDiffRequest, GitHistoryRequest};
use crate::ids::{
    AutomationGraphId, OperatorAuditId, OperatorPrincipalId, OperatorTokenId, RequestId,
    ScheduledTaskId, VibexSessionId, WorkspaceId,
};
use crate::permission::{
    ApprovalResponder, PermissionRequest, PermissionResolution, PermissionResponseKind,
    PermissionRiskCategory,
};
use crate::runtime::{
    AgentSessionRuntimeSelectionState, AgentTokenUsage, RuntimeSelectionInteraction,
    SessionRuntimeOptionCatalog, SessionRuntimeSelection, SetDesiredAgentSessionRuntimeRequest,
};
use crate::scheduled_task::{
    ScheduledTaskCreateRequest, ScheduledTaskListRequest, ScheduledTaskRunListRequest,
    ScheduledTaskStatus, ScheduledTaskUpdateRequest,
};
use crate::team::{
    HumanDelegationRequest, SessionTreeRequest, TeamAcknowledgeRequest, TeamSnapshotRequest,
    TeamTaskControlRequest,
};
use std::collections::BTreeMap;

use crate::timeline::MessageAttachment;
use crate::usage::{AgentUsageStatistics, AgentUsageStatisticsRequest};
use crate::vibex_use::VibexUseMention;

pub const DEFAULT_OPERATOR_PORT: u16 = 8766;
pub const DEFAULT_OPERATOR_HOST: &str = "127.0.0.1";
pub const DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE: u32 = 60;
pub const DEFAULT_OPERATOR_EVENT_RETENTION_DAYS: u32 = 7;
pub const DEFAULT_OPERATOR_AUDIT_RETENTION_DAYS: u32 = 180;

/// Runtime-wide Operator Access configuration persisted in `vibex.db`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorConfig {
    /// Disabled by default (Principle 4: default disabled, explicit opt-in).
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_operator_host")]
    pub listen_host: String,
    #[serde(default = "default_operator_port")]
    pub listen_port: u16,
    /// Explicit acknowledgment when listening on non-loopback behind TLS / tailnet / reverse proxy.
    #[serde(default)]
    pub public_mode: bool,
    /// Host header allowlist for HTTP/MCP requests when non-empty.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Allowed browser Origins; empty rejects all requests carrying an `Origin` header.
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    #[serde(default = "default_rate_limit")]
    pub rate_limit_per_minute: u32,
    #[serde(default = "default_event_retention_days")]
    pub event_retention_days: u32,
    #[serde(default = "default_audit_retention_days")]
    pub audit_retention_days: u32,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_operator_host() -> String {
    DEFAULT_OPERATOR_HOST.to_string()
}

const fn default_operator_port() -> u16 {
    DEFAULT_OPERATOR_PORT
}

const fn default_rate_limit() -> u32 {
    DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE
}

const fn default_event_retention_days() -> u32 {
    DEFAULT_OPERATOR_EVENT_RETENTION_DAYS
}

const fn default_audit_retention_days() -> u32 {
    DEFAULT_OPERATOR_AUDIT_RETENTION_DAYS
}

impl Default for OperatorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            listen_host: DEFAULT_OPERATOR_HOST.to_string(),
            listen_port: DEFAULT_OPERATOR_PORT,
            public_mode: false,
            allowed_hosts: Vec::new(),
            allowed_origins: Vec::new(),
            rate_limit_per_minute: DEFAULT_OPERATOR_RATE_LIMIT_PER_MINUTE,
            event_retention_days: DEFAULT_OPERATOR_EVENT_RETENTION_DAYS,
            audit_retention_days: DEFAULT_OPERATOR_AUDIT_RETENTION_DAYS,
            updated_at_ms: 0,
        }
    }
}

impl OperatorConfig {
    pub fn is_loopback_host(&self) -> bool {
        let host = self.listen_host.trim();
        host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")
    }

    pub fn validate(&self) -> crate::VibexResult<()> {
        if self.listen_host.trim().is_empty() {
            return Err(crate::VibexError::validation(
                "operator_listen_host_invalid",
                "operator listen host must not be empty",
            ));
        }
        if !self.is_loopback_host() {
            if !self.public_mode {
                return Err(crate::VibexError::validation(
                    "operator_public_mode_required",
                    "non-loopback operator bind requires publicMode=true behind TLS or tailnet",
                ));
            }
            if self.allowed_hosts.is_empty() {
                return Err(crate::VibexError::validation(
                    "operator_allowed_hosts_required",
                    "non-loopback operator bind requires an explicit allowedHosts list",
                ));
            }
        }
        if self.rate_limit_per_minute == 0 {
            return Err(crate::VibexError::validation(
                "operator_rate_limit_invalid",
                "operator rateLimitPerMinute must be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Live status snapshot reported to CLI and Settings UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorStatusSnapshot {
    pub config: OperatorConfig,
    pub running: bool,
    pub endpoint: Option<String>,
    pub active_principals: usize,
}

// ---------------------------------------------------------------------------
// Scopes & Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum OperatorScope {
    #[serde(rename = "sessions.read")]
    SessionsRead,
    #[serde(rename = "sessions.write")]
    SessionsWrite,
    #[serde(rename = "sessions.manage")]
    SessionsManage,
    #[serde(rename = "sessions.delete")]
    SessionsDelete,
    #[serde(rename = "sessions.prompt")]
    SessionsPrompt,
    #[serde(rename = "sessions.interrupt")]
    SessionsInterrupt,
    #[serde(rename = "runtime.select")]
    RuntimeSelect,
    #[serde(rename = "delegation.manage")]
    DelegationManage,
    #[serde(rename = "team.read")]
    TeamRead,
    #[serde(rename = "approvals.read")]
    ApprovalsRead,
    #[serde(rename = "approvals.resolve")]
    ApprovalsResolve,
    #[serde(rename = "workbench.read")]
    WorkbenchRead,
    #[serde(rename = "files.write", alias = "workbench.write")]
    FilesWrite,
    #[serde(rename = "scheduled.manage")]
    ScheduledManage,
    #[serde(rename = "automation.manage")]
    AutomationManage,
    #[serde(rename = "usage.read")]
    UsageRead,
    #[serde(rename = "events.read")]
    EventsRead,
}

impl OperatorScope {
    pub const ALL: &'static [Self] = &[
        Self::SessionsRead,
        Self::SessionsWrite,
        Self::SessionsManage,
        Self::SessionsDelete,
        Self::SessionsPrompt,
        Self::SessionsInterrupt,
        Self::RuntimeSelect,
        Self::DelegationManage,
        Self::TeamRead,
        Self::ApprovalsRead,
        Self::ApprovalsResolve,
        Self::WorkbenchRead,
        Self::FilesWrite,
        Self::ScheduledManage,
        Self::AutomationManage,
        Self::UsageRead,
        Self::EventsRead,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::SessionsRead => "sessions.read",
            Self::SessionsWrite => "sessions.write",
            Self::SessionsManage => "sessions.manage",
            Self::SessionsDelete => "sessions.delete",
            Self::SessionsPrompt => "sessions.prompt",
            Self::SessionsInterrupt => "sessions.interrupt",
            Self::RuntimeSelect => "runtime.select",
            Self::DelegationManage => "delegation.manage",
            Self::TeamRead => "team.read",
            Self::ApprovalsRead => "approvals.read",
            Self::ApprovalsResolve => "approvals.resolve",
            Self::WorkbenchRead => "workbench.read",
            Self::FilesWrite => "files.write",
            Self::ScheduledManage => "scheduled.manage",
            Self::AutomationManage => "automation.manage",
            Self::UsageRead => "usage.read",
            Self::EventsRead => "events.read",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim() {
            "sessions.read" => Self::SessionsRead,
            "sessions.write" => Self::SessionsWrite,
            "sessions.manage" => Self::SessionsManage,
            "sessions.delete" => Self::SessionsDelete,
            "sessions.prompt" => Self::SessionsPrompt,
            "sessions.interrupt" => Self::SessionsInterrupt,
            "runtime.select" => Self::RuntimeSelect,
            "delegation.manage" => Self::DelegationManage,
            "team.read" => Self::TeamRead,
            "approvals.read" => Self::ApprovalsRead,
            "approvals.resolve" => Self::ApprovalsResolve,
            "workbench.read" => Self::WorkbenchRead,
            "files.write" | "workbench.write" => Self::FilesWrite,
            "scheduled.manage" => Self::ScheduledManage,
            "automation.manage" => Self::AutomationManage,
            "usage.read" => Self::UsageRead,
            "events.read" => Self::EventsRead,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorPreset {
    Observer,
    Operator,
    Approver,
    Admin,
}

impl OperatorPreset {
    pub fn scopes(&self) -> Vec<OperatorScope> {
        use OperatorScope::*;
        match self {
            Self::Observer => vec![SessionsRead, TeamRead, ApprovalsRead, UsageRead, EventsRead],
            Self::Operator => vec![
                SessionsRead,
                SessionsWrite,
                SessionsManage,
                SessionsPrompt,
                SessionsInterrupt,
                RuntimeSelect,
                DelegationManage,
                TeamRead,
                ApprovalsRead,
                UsageRead,
                EventsRead,
            ],
            Self::Approver => {
                let mut scopes = Self::Operator.scopes();
                scopes.push(ApprovalsResolve);
                scopes
            }
            Self::Admin => {
                // High-risk scopes (`files.write`, `sessions.delete`) stay excluded from
                // default presets unless explicitly granted via custom scopes (Principle 5).
                let mut scopes = Self::Approver.scopes();
                scopes.extend([WorkbenchRead, ScheduledManage, AutomationManage]);
                scopes
            }
        }
    }

    pub const fn issuable_in_current_phase(&self) -> bool {
        matches!(
            self,
            Self::Observer | Self::Operator | Self::Approver | Self::Admin
        )
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "observer" => Self::Observer,
            "operator" => Self::Operator,
            "approver" => Self::Approver,
            "admin" => Self::Admin,
            _ => return None,
        })
    }
}

// ---------------------------------------------------------------------------
// Approval Policy Engine Contracts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorApprovalDecision {
    Allow,
    Escalate,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorApprovalRule {
    /// Optional workspace roots this rule applies to; empty matches any workspace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    /// Optional Agent IDs this rule applies to; empty matches any Agent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// Risk categories this rule applies to; empty matches any category.
    #[serde(default)]
    pub risk_categories: Vec<PermissionRiskCategory>,
    pub decision: OperatorApprovalDecision,
    #[serde(default)]
    pub allow_session_grant: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorApprovalPolicy {
    #[serde(default)]
    pub rules: Vec<OperatorApprovalRule>,
    pub default_decision: OperatorApprovalDecision,
    /// Policy applied when resolving `ElicitationRequest` (`Accept` answers).
    /// Defaults to `Allow` for `Approver` principals unless restricted to `Escalate` / `Deny`.
    #[serde(default = "default_elicitation_decision")]
    pub elicitation_decision: OperatorApprovalDecision,
}

const fn default_elicitation_decision() -> OperatorApprovalDecision {
    OperatorApprovalDecision::Allow
}

// ---------------------------------------------------------------------------
// Principals & Tokens
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorPrincipalStatus {
    Active,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorPrincipal {
    pub principal_id: OperatorPrincipalId,
    pub display_name: String,
    pub scopes: Vec<OperatorScope>,
    #[serde(default)]
    pub workspace_allowlist: Vec<String>,
    #[serde(default)]
    pub agent_allowlist: Vec<String>,
    pub status: OperatorPrincipalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<OperatorApprovalPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_minute: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    /// Whether an HMAC signing secret is configured for `webhook_url` (write-only).
    #[serde(default)]
    pub has_webhook_secret: bool,
    #[serde(default)]
    pub webhook_failures: u32,
    #[serde(default)]
    pub last_acked_seq: u64,
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
    pub expires_at_ms: i64,
    /// Masked preview of the latest active token secret (e.g. `vbx_op_a554••••5052`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_preview: Option<String>,
    /// Whether the latest active token secret is stored and can be revealed on demand.
    #[serde(default)]
    pub can_reveal_secret: bool,
}

impl OperatorPrincipal {
    pub fn is_usable_at(&self, now_ms: i64) -> bool {
        self.status == OperatorPrincipalStatus::Active && now_ms < self.expires_at_ms
    }

    pub fn has_scope(&self, scope: OperatorScope) -> bool {
        self.scopes.contains(&scope)
    }

    pub fn allows_workspace(&self, workspace_root: &str) -> bool {
        if self.workspace_allowlist.is_empty() {
            return true;
        }
        let target = normalize_workspace_path_str(workspace_root);
        self.workspace_allowlist.iter().any(|allowed| {
            let root = normalize_workspace_path_str(allowed);
            target == root
                || target
                    .strip_prefix(&root)
                    .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
        })
    }

    pub fn allows_agent(&self, agent_id: &str) -> bool {
        self.agent_allowlist.is_empty()
            || self
                .agent_allowlist
                .iter()
                .any(|allowed| allowed == agent_id)
    }
}

/// Canonicalizes a path when it exists on disk, falling back to lexical normalization.
pub fn normalize_workspace_path_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = std::path::Path::new(trimmed);
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical.to_string_lossy().into_owned();
    }
    let mut normalized = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let rendered = normalized.to_string_lossy().into_owned();
    if rendered.len() > 1 {
        rendered.trim_end_matches(['/', '\\']).to_string()
    } else {
        rendered
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorTokenRecord {
    pub token_id: OperatorTokenId,
    pub principal_id: OperatorPrincipalId,
    pub token_hash: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    pub last_used_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
}

impl OperatorTokenRecord {
    pub fn is_usable_at(&self, now_ms: i64) -> bool {
        self.revoked_at_ms.is_none() && self.expires_at_ms.is_none_or(|exp| now_ms < exp)
    }
}

pub fn operator_token_hash(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn mask_operator_token_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.len() >= 18 {
        format!("{}••••{}", &trimmed[..11], &trimmed[trimmed.len() - 4..])
    } else if trimmed.len() >= 8 {
        format!("{}••••", &trimmed[..4])
    } else {
        "••••".to_string()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorIssueTokenRequest {
    pub display_name: String,
    pub preset: OperatorPreset,
    #[serde(default)]
    pub extra_scopes: Vec<OperatorScope>,
    /// Optional explicit scope set overriding `preset + extra_scopes` when non-empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_scopes: Option<Vec<OperatorScope>>,
    pub ttl_days: u32,
    #[serde(default)]
    pub workspace_allowlist: Vec<String>,
    #[serde(default)]
    pub agent_allowlist: Vec<String>,
    #[serde(default)]
    pub approval_policy: Option<OperatorApprovalPolicy>,
    #[serde(default)]
    pub rate_limit_per_minute: Option<u32>,
    #[serde(default)]
    pub webhook_url: Option<String>,
    #[serde(default)]
    pub webhook_secret: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRotateTokenRequest {
    pub principal_id: OperatorPrincipalId,
    /// Grace window in seconds during which the previous token remains accepted (default 300s).
    #[serde(default = "default_overlap_seconds")]
    pub overlap_seconds: u32,
    #[serde(default)]
    pub extend_ttl_days: Option<u32>,
}

const fn default_overlap_seconds() -> u32 {
    300
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdatePrincipalRequest {
    pub principal_id: OperatorPrincipalId,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub scopes: Option<Vec<OperatorScope>>,
    #[serde(default)]
    pub workspace_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub agent_allowlist: Option<Vec<String>>,
    #[serde(default)]
    pub approval_policy: Option<OperatorApprovalPolicy>,
    #[serde(default)]
    pub clear_approval_policy: bool,
    #[serde(default)]
    pub rate_limit_per_minute: Option<u32>,
    #[serde(default)]
    pub clear_rate_limit: bool,
    #[serde(default)]
    pub webhook_url: Option<String>,
    #[serde(default)]
    pub clear_webhook: bool,
    #[serde(default)]
    pub webhook_secret: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorIssuedToken {
    pub principal: OperatorPrincipal,
    pub token_id: OperatorTokenId,
    pub secret: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorTokenSecret {
    pub principal_id: OperatorPrincipalId,
    pub token_id: OperatorTokenId,
    pub secret: String,
}

impl std::fmt::Debug for OperatorTokenSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorTokenSecret")
            .field("principal_id", &self.principal_id)
            .field("token_id", &self.token_id)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl std::fmt::Debug for OperatorIssueTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorIssueTokenRequest")
            .field("display_name", &self.display_name)
            .field("preset", &self.preset)
            .field("ttl_days", &self.ttl_days)
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

// ---------------------------------------------------------------------------
// Tool Names & Descriptor
// ---------------------------------------------------------------------------

pub const MAX_OPERATOR_WAIT_MS: u64 = 25_000;

pub mod tool_names {
    // Session & turn lifecycle
    pub const LIST_SESSIONS: &str = "vibex_list_sessions";
    pub const GET_SESSION: &str = "vibex_get_session";
    pub const FETCH_TIMELINE: &str = "vibex_fetch_timeline";
    pub const READ_TIMELINE_ATTACHMENT: &str = "vibex_read_timeline_attachment";
    pub const CREATE_SESSION: &str = "vibex_create_session";
    pub const SEND_MESSAGE: &str = "vibex_send_message";
    pub const CONTINUE_TURN: &str = "vibex_continue_turn";
    pub const INTERRUPT: &str = "vibex_interrupt";
    pub const FORK_SESSION: &str = "vibex_fork_session";
    pub const RENAME_SESSION: &str = "vibex_rename_session";
    pub const ARCHIVE_SESSION: &str = "vibex_archive_session";
    pub const UNARCHIVE_SESSION: &str = "vibex_unarchive_session";
    pub const DELETE_SESSION: &str = "vibex_delete_session";

    // Runtime, events & usage
    pub const LIST_RUNTIME_OPTIONS: &str = "vibex_list_runtime_options";
    pub const SET_RUNTIME: &str = "vibex_set_runtime";
    pub const POLL_EVENTS: &str = "vibex_poll_events";
    pub const GET_USAGE: &str = "vibex_get_usage";

    // Team, delegation, goal & approvals
    pub const DELEGATE_SESSION: &str = "vibex_delegate_session";
    pub const GET_TEAM_SNAPSHOT: &str = "vibex_get_team_snapshot";
    pub const GET_SESSION_TREE: &str = "vibex_get_session_tree";
    pub const CONTROL_TEAM_TASK: &str = "vibex_control_team_task";
    pub const CONTROL_GOAL: &str = "vibex_control_goal";
    pub const ACKNOWLEDGE_TEAM_EVENTS: &str = "vibex_acknowledge_team_events";
    pub const LIST_PENDING_APPROVALS: &str = "vibex_list_pending_approvals";
    pub const RESOLVE_PERMISSION: &str = "vibex_resolve_permission";
    pub const RESOLVE_ELICITATION: &str = "vibex_resolve_elicitation";

    // Workbench (workspaces, files, git)
    pub const LIST_WORKSPACES: &str = "vibex_list_workspaces";
    pub const LIST_FILES: &str = "vibex_list_files";
    pub const READ_FILE: &str = "vibex_read_file";
    pub const SEARCH_FILES: &str = "vibex_search_files";
    pub const WRITE_FILE: &str = "vibex_write_file";
    pub const GIT_STATUS: &str = "vibex_git_status";
    pub const GIT_DIFF: &str = "vibex_git_diff";
    pub const GIT_LOG: &str = "vibex_git_log";

    // Automation graphs
    pub const LIST_AUTOMATIONS: &str = "vibex_list_automations";
    pub const CREATE_AUTOMATION: &str = "vibex_create_automation";
    pub const UPDATE_AUTOMATION: &str = "vibex_update_automation";
    pub const PAUSE_AUTOMATION: &str = "vibex_pause_automation";
    pub const RESUME_AUTOMATION: &str = "vibex_resume_automation";
    pub const ARCHIVE_AUTOMATION: &str = "vibex_archive_automation";
    pub const RUN_AUTOMATION: &str = "vibex_run_automation";
    pub const LIST_AUTOMATION_RUNS: &str = "vibex_list_automation_runs";
    pub const CANCEL_AUTOMATION_RUN: &str = "vibex_cancel_automation_run";

    // Scheduled tasks
    pub const LIST_SCHEDULED_TASKS: &str = "vibex_list_scheduled_tasks";
    pub const CREATE_SCHEDULED_TASK: &str = "vibex_create_scheduled_task";
    pub const UPDATE_SCHEDULED_TASK: &str = "vibex_update_scheduled_task";
    pub const SET_SCHEDULED_TASK_STATUS: &str = "vibex_set_scheduled_task_status";
    pub const DELETE_SCHEDULED_TASK: &str = "vibex_delete_scheduled_task";
    pub const LIST_SCHEDULED_TASK_RUNS: &str = "vibex_list_scheduled_task_runs";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorToolDescriptor {
    pub name: &'static str,
    pub description: &'static str,
    pub required_scope: OperatorScope,
    pub mutating: bool,
    /// Exempt from per-principal rate limiting so approval recovery is never starved.
    pub exempt_from_rate_limit: bool,
    pub input_schema: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Tool Request & Response DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListSessionsRequest {
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default)]
    pub timeline_limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSessionRefRequest {
    pub session_id: VibexSessionId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorFetchTimelineToolRequest {
    pub fetch: FetchTimelineRequest,
    /// When true, materialize local file attachments on user messages as bounded `data:<mime>;base64,...` URIs.
    #[serde(default)]
    pub inline_attachments: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorReadTimelineAttachmentToolRequest {
    pub session_id: VibexSessionId,
    pub sequence: u64,
    #[serde(default)]
    pub attachment_index: usize,
    /// Optional maximum byte count to return (default 10 MiB, hard cap 20 MiB).
    #[serde(default)]
    pub max_bytes: Option<usize>,
    /// When true (default), also include `textContent` for valid UTF-8 text attachments up to 1 MiB.
    #[serde(default = "default_true")]
    pub include_text: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorTimelineAttachmentContent {
    pub session_id: VibexSessionId,
    pub sequence: u64,
    pub attachment_index: usize,
    pub label: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub truncated: bool,
    pub data_base64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateSessionToolRequest {
    pub create: CreateAgentSessionRequest,
    #[serde(default)]
    pub initial_prompt: Option<String>,
    #[serde(default)]
    pub mentions: Vec<VibexUseMention>,
    /// Optional bounded wait (up to 25,000ms) for the initial turn to settle or request input.
    #[serde(default)]
    pub wait_ms: Option<u64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateSessionResponse {
    pub session: AgentSession,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission: Option<MessageSubmissionState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSendMessageToolRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send: Option<SendAgentMessageRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_runtime: Option<SessionRuntimeSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<VibexUseMention>,
    /// Optional bounded wait (up to 25,000ms) for the submitted turn to settle or request input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl OperatorSendMessageToolRequest {
    pub fn target_session_id(&self) -> Option<&VibexSessionId> {
        self.send
            .as_ref()
            .map(|s| &s.session_id)
            .or(self.session_id.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSendMessageResponse {
    pub submission: MessageSubmissionState,
    pub session: AgentSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorContinueTurnToolRequest {
    pub continue_turn: ContinueAgentTurnRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorForkSessionToolRequest {
    pub fork: ForkAgentSessionRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRenameSessionToolRequest {
    pub rename: RenameAgentSessionRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListRuntimeOptionsRequest {
    #[serde(default)]
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRuntimeOptionsResponse {
    pub catalog: SessionRuntimeOptionCatalog,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_selection: Option<AgentSessionRuntimeSelectionState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSetRuntimeToolRequest {
    pub session_id: VibexSessionId,
    pub expected_revision: i64,
    pub expected_selection_revision: i64,
    pub desired: SessionRuntimeSelection,
    #[serde(default = "default_runtime_interaction")]
    pub interaction: RuntimeSelectionInteraction,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

const fn default_runtime_interaction() -> RuntimeSelectionInteraction {
    RuntimeSelectionInteraction::Seamless
}

impl OperatorSetRuntimeToolRequest {
    pub fn into_runtime_request(
        self,
        fallback_idempotency_key: String,
    ) -> SetDesiredAgentSessionRuntimeRequest {
        let key = self
            .idempotency_key
            .filter(|k| !k.trim().is_empty())
            .unwrap_or(fallback_idempotency_key);
        SetDesiredAgentSessionRuntimeRequest {
            session_id: self.session_id,
            idempotency_key: key,
            expected_revision: self.expected_revision,
            expected_selection_revision: self.expected_selection_revision,
            desired: self.desired,
            interaction: self.interaction,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorPollEventsRequest {
    #[serde(default)]
    pub since_seq: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub ack: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGetUsageRequest {
    #[serde(default)]
    pub statistics: Option<AgentUsageStatisticsRequest>,
    #[serde(default)]
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUsageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statistics: Option<AgentUsageStatistics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token_usage: Option<AgentTokenUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorDelegateToolRequest {
    pub delegate: HumanDelegationRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorTeamSnapshotToolRequest {
    pub snapshot: TeamSnapshotRequest,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSessionTreeToolRequest {
    #[serde(default)]
    pub tree: SessionTreeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorControlTeamTaskToolRequest {
    pub control: TeamTaskControlRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorControlGoalToolRequest {
    pub goal: AgentGoalControlRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAckTeamEventsToolRequest {
    pub ack: TeamAcknowledgeRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListPendingApprovalsRequest {
    #[serde(default)]
    pub session_id: Option<VibexSessionId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorPendingApprovalsResponse {
    pub permissions: Vec<PermissionRequest>,
    pub elicitations: Vec<ElicitationRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorResolvePermissionToolRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve: Option<ResolvePermissionRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<RequestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<PermissionResponseKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_resolution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl OperatorResolvePermissionToolRequest {
    pub fn into_resolve_request(
        self,
        now_ms: i64,
        principal: &OperatorPrincipal,
    ) -> crate::error::VibexResult<ResolvePermissionRequest> {
        let responder = Some(ApprovalResponder::Operator {
            principal_id: principal.principal_id.clone(),
            label: principal.display_name.clone(),
        });
        if let Some(mut req) = self.resolve {
            req.resolution.responder = responder;
            req.resolution.responder_device_id = None;
            if req.resolution.resolved_at_ms <= 0 {
                req.resolution.resolved_at_ms = now_ms;
            }
            return Ok(req);
        }
        let session_id = self.session_id.ok_or_else(|| {
            crate::error::VibexError::validation(
                "operator_invalid_arguments",
                "sessionId (or resolve.sessionId) is required",
            )
        })?;
        let request_id = self.request_id.ok_or_else(|| {
            crate::error::VibexError::validation(
                "operator_invalid_arguments",
                "requestId (or resolve.requestId) is required",
            )
        })?;
        let response = self.response.ok_or_else(|| {
            crate::error::VibexError::validation(
                "operator_invalid_arguments",
                "response (or resolve.resolution.response) is required",
            )
        })?;
        Ok(ResolvePermissionRequest {
            session_id: session_id.clone(),
            request_id: request_id.clone(),
            resolution: PermissionResolution {
                request_id,
                session_id,
                response,
                responder_device_id: None,
                provider_resolution_id: self.provider_resolution_id,
                note: self.note,
                resolved_at_ms: now_ms,
                responder,
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorResolveElicitationToolRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve: Option<ResolveElicitationRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<RequestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ElicitationResolutionAction>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, ElicitationAnswerValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

impl OperatorResolveElicitationToolRequest {
    pub fn into_resolve_request(
        self,
        now_ms: i64,
    ) -> crate::error::VibexResult<ResolveElicitationRequest> {
        if let Some(mut req) = self.resolve {
            req.resolution.responder_device_id = None;
            if req.resolution.resolved_at_ms <= 0 {
                req.resolution.resolved_at_ms = now_ms;
            }
            return Ok(req);
        }
        let session_id = self.session_id.ok_or_else(|| {
            crate::error::VibexError::validation(
                "operator_invalid_arguments",
                "sessionId (or resolve.sessionId) is required",
            )
        })?;
        let request_id = self.request_id.ok_or_else(|| {
            crate::error::VibexError::validation(
                "operator_invalid_arguments",
                "requestId (or resolve.requestId) is required",
            )
        })?;
        let action = self.action.ok_or_else(|| {
            crate::error::VibexError::validation(
                "operator_invalid_arguments",
                "action (or resolve.resolution.action) is required",
            )
        })?;
        Ok(ResolveElicitationRequest {
            session_id: session_id.clone(),
            request_id: request_id.clone(),
            resolution: ElicitationResolution {
                request_id,
                session_id,
                action,
                answers: self.answers,
                responder_device_id: None,
                resolved_at_ms: now_ms,
            },
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorEmptyRequest {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorWorkspaceRefRequest {
    pub workspace_id: WorkspaceId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListFilesToolRequest {
    pub tree: FileTreeRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorReadFileToolRequest {
    pub read: FileReadRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSearchFilesToolRequest {
    pub search: FileSearchRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorWriteFileToolRequest {
    pub write: FileWriteRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitDiffToolRequest {
    pub diff: GitDiffRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorGitLogToolRequest {
    pub history: GitHistoryRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListAutomationsToolRequest {
    pub list: AutomationGraphListRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateAutomationToolRequest {
    pub create: AutomationGraphCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateAutomationToolRequest {
    pub update: AutomationGraphUpdateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAutomationRefRequest {
    pub graph_id: AutomationGraphId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorRunAutomationToolRequest {
    pub start: AutomationRunStartRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListAutomationRunsToolRequest {
    pub list: AutomationRunListRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCancelAutomationRunToolRequest {
    pub cancel: AutomationRunCancelRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListScheduledTasksToolRequest {
    pub list: ScheduledTaskListRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorCreateScheduledTaskToolRequest {
    pub create: ScheduledTaskCreateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorUpdateScheduledTaskToolRequest {
    pub update: ScheduledTaskUpdateRequest,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorSetScheduledTaskStatusToolRequest {
    pub task_id: ScheduledTaskId,
    pub status: ScheduledTaskStatus,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorScheduledTaskRefRequest {
    pub task_id: ScheduledTaskId,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorListScheduledTaskRunsToolRequest {
    pub list: ScheduledTaskRunListRequest,
}

// ---------------------------------------------------------------------------
// Unified HTTP Envelope, Durable Events & Audit Records
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorHttpError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorHttpEnvelope {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<OperatorHttpError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_id: Option<OperatorAuditId>,
}

impl OperatorHttpEnvelope {
    pub fn ok(result: serde_json::Value, audit_id: Option<OperatorAuditId>) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
            audit_id,
        }
    }

    pub fn err(
        code: impl Into<String>,
        message: impl Into<String>,
        audit_id: Option<OperatorAuditId>,
    ) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(OperatorHttpError {
                code: code.into(),
                message: message.into(),
            }),
            audit_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorEventKind {
    SessionCreated,
    SessionStateChanged,
    TurnCompleted,
    TurnFailed,
    PermissionRequested,
    ElicitationRequested,
    DelegationCompleted,
    GoalBlocked,
    TeamTaskChanged,
}

impl OperatorEventKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionCreated => "session_created",
            Self::SessionStateChanged => "session_state_changed",
            Self::TurnCompleted => "turn_completed",
            Self::TurnFailed => "turn_failed",
            Self::PermissionRequested => "permission_requested",
            Self::ElicitationRequested => "elicitation_requested",
            Self::DelegationCompleted => "delegation_completed",
            Self::GoalBlocked => "goal_blocked",
            Self::TeamTaskChanged => "team_task_changed",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "session_created" => Some(Self::SessionCreated),
            "session_state_changed" => Some(Self::SessionStateChanged),
            "turn_completed" => Some(Self::TurnCompleted),
            "turn_failed" => Some(Self::TurnFailed),
            "permission_requested" => Some(Self::PermissionRequested),
            "elicitation_requested" => Some(Self::ElicitationRequested),
            "delegation_completed" => Some(Self::DelegationCompleted),
            "goal_blocked" => Some(Self::GoalBlocked),
            "team_task_changed" => Some(Self::TeamTaskChanged),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorEvent {
    pub seq: u64,
    pub kind: OperatorEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<VibexSessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub payload: serde_json::Value,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorEventPollResponse {
    pub events: Vec<OperatorEvent>,
    pub next_seq: u64,
    pub reset_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperatorAuditOutcome {
    Ok,
    Denied,
    Error,
}

impl OperatorAuditOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Denied => "denied",
            Self::Error => "error",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "ok" => Some(Self::Ok),
            "denied" => Some(Self::Denied),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAuditRecord {
    pub audit_id: OperatorAuditId,
    pub principal_id: Option<OperatorPrincipalId>,
    pub tool_name: String,
    pub session_id: Option<VibexSessionId>,
    pub outcome: OperatorAuditOutcome,
    pub error_code: Option<String>,
    pub duration_ms: u64,
    pub summary: serde_json::Value,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperatorAuditListRequest {
    #[serde(default)]
    pub principal_id: Option<OperatorPrincipalId>,
    #[serde(default)]
    pub limit: Option<u32>,
}

// ---------------------------------------------------------------------------
// Unified Tool Registry & Input Schemas
// ---------------------------------------------------------------------------

fn runtime_selection_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["agentId", "authSource", "model"],
        "properties": {
            "agentId": { "type": "string", "description": "Agent identifier (e.g. codex, claude-code)" },
            "authSource": {
                "type": "object",
                "required": ["kind"],
                "properties": {
                    "kind": { "type": "string", "enum": ["provider_profile", "agent_account", "model_route"] },
                    "providerProfileId": { "type": "string" },
                    "authContextId": { "type": "string" },
                    "modelRouteId": { "type": "string" }
                }
            },
            "model": {
                "type": "object",
                "required": ["kind"],
                "properties": {
                    "kind": { "type": "string", "enum": ["explicit", "agent_default"] },
                    "modelId": { "type": "string" }
                }
            },
            "reasoningEffort": { "type": ["string", "null"] },
            "modeId": { "type": ["string", "null"] },
            "configValues": { "type": "object", "additionalProperties": { "type": "string" } }
        }
    })
}

fn safety_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["permissionMode", "askOnRisk", "bypassAllPermissions"],
        "properties": {
            "permissionMode": { "type": "string", "enum": ["read_only", "workspace_write", "full_access"] },
            "askOnRisk": { "type": "boolean" },
            "bypassAllPermissions": { "type": "boolean" }
        }
    })
}

fn session_ref_schema(mutating: bool) -> serde_json::Value {
    if mutating {
        serde_json::json!({
            "type": "object",
            "required": ["sessionId"],
            "properties": {
                "sessionId": { "type": "string" },
                "idempotencyKey": { "type": "string" }
            }
        })
    } else {
        serde_json::json!({
            "type": "object",
            "required": ["sessionId"],
            "properties": { "sessionId": { "type": "string" } }
        })
    }
}

pub fn operator_tool_descriptor(name: &str) -> Option<OperatorToolDescriptor> {
    operator_tool_registry()
        .into_iter()
        .find(|tool| tool.name == name)
}

pub fn operator_tool_registry() -> Vec<OperatorToolDescriptor> {
    use serde_json::json;
    use tool_names::*;
    let rt_sel = runtime_selection_schema();
    let safety = safety_schema();

    vec![
        OperatorToolDescriptor {
            name: LIST_SESSIONS,
            description: "List agent sessions visible to this operator principal.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "includeArchived": { "type": "boolean" },
                    "timelineLimit": { "type": "integer", "minimum": 0, "maximum": 500 }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GET_SESSION,
            description: "Get authoritative metadata for a single agent session.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: session_ref_schema(false),
        },
        OperatorToolDescriptor {
            name: FETCH_TIMELINE,
            description: "Fetch paginated timeline items for a session. Pass inlineAttachments=true to embed bounded base64 data URIs for local user-message attachments.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["fetch"],
                "properties": {
                    "fetch": {
                        "type": "object",
                        "required": ["sessionId", "limit"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "afterSequence": { "type": ["integer", "null"] },
                            "beforeSequence": { "type": ["integer", "null"] },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 500 },
                            "maxTurns": { "type": "integer", "minimum": 1 },
                            "maxBytes": { "type": "integer", "minimum": 1 }
                        }
                    },
                    "inlineAttachments": { "type": "boolean" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: READ_TIMELINE_ATTACHMENT,
            description: "Read the binary/image or text content of an attachment on a specific timeline item in an authorized session.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "sequence"],
                "properties": {
                    "sessionId": { "type": "string" },
                    "sequence": { "type": "integer", "minimum": 1 },
                    "attachmentIndex": { "type": "integer", "minimum": 0 },
                    "maxBytes": { "type": "integer", "minimum": 1, "maximum": 20971520 },
                    "includeText": { "type": "boolean" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_SESSION,
            description: "Create a new agent session and optionally enqueue an initial prompt.",
            required_scope: OperatorScope::SessionsWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "required": ["runtime", "workspaceRoot", "workspaceMode"],
                        "properties": {
                            "runtime": rt_sel.clone(),
                            "workspaceRoot": { "type": "string" },
                            "workspaceMode": { "type": "string", "enum": ["current_checkout", "managed_worktree"] },
                            "title": { "type": ["string", "null"] },
                            "safety": safety.clone(),
                            "sessionId": { "type": "string" },
                            "deferRuntimeMaterialization": { "type": "boolean" }
                        }
                    },
                    "initialPrompt": { "type": "string" },
                    "mentions": { "type": "array", "items": { "type": "object" } },
                    "waitMs": { "type": "integer", "minimum": 0, "maximum": MAX_OPERATOR_WAIT_MS },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: SEND_MESSAGE,
            description: "Enqueue a prompt on an existing session with optional @mentions and bounded wait.",
            required_scope: OperatorScope::SessionsPrompt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "text": { "type": "string" },
                    "desiredRuntime": rt_sel.clone(),
                    "attachments": { "type": "array", "items": { "type": "object" } },
                    "reasoningEffort": { "type": "string" },
                    "mentions": { "type": "array", "items": { "type": "object" } },
                    "send": {
                        "type": "object",
                        "required": ["sessionId", "messageIdempotencyKey", "desiredRuntime", "text"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "messageIdempotencyKey": { "type": "string" },
                            "desiredRuntime": rt_sel.clone(),
                            "text": { "type": "string" },
                            "attachments": { "type": "array", "items": { "type": "object" } },
                            "mentions": { "type": "array", "items": { "type": "object" } },
                            "reasoningEffort": { "type": "string" }
                        }
                    },
                    "waitMs": { "type": "integer", "minimum": 0, "maximum": MAX_OPERATOR_WAIT_MS },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CONTINUE_TURN,
            description: "Continue an interrupted or incomplete turn on a session.",
            required_scope: OperatorScope::SessionsPrompt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["continueTurn"],
                "properties": {
                    "continueTurn": {
                        "type": "object",
                        "required": ["sessionId"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "correlationId": { "type": ["string", "null"] }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: INTERRUPT,
            description: "Interrupt the currently running turn on a session.",
            required_scope: OperatorScope::SessionsInterrupt,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: session_ref_schema(true),
        },
        OperatorToolDescriptor {
            name: FORK_SESSION,
            description: "Fork an existing session through a target timeline sequence.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["fork"],
                "properties": {
                    "fork": {
                        "type": "object",
                        "required": ["sourceSessionId", "throughSequence"],
                        "properties": {
                            "sourceSessionId": { "type": "string" },
                            "throughSequence": { "type": "integer" },
                            "expectedSourceEndSequence": { "type": ["integer", "null"] }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RENAME_SESSION,
            description: "Rename a session title.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["rename"],
                "properties": {
                    "rename": {
                        "type": "object",
                        "required": ["sessionId", "title"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "title": { "type": "string" }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: ARCHIVE_SESSION,
            description: "Archive a session.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: session_ref_schema(true),
        },
        OperatorToolDescriptor {
            name: UNARCHIVE_SESSION,
            description: "Unarchive an archived session.",
            required_scope: OperatorScope::SessionsManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: session_ref_schema(true),
        },
        OperatorToolDescriptor {
            name: DELETE_SESSION,
            description: "Permanently soft-delete a session (requires explicit sessions.delete scope).",
            required_scope: OperatorScope::SessionsDelete,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: session_ref_schema(true),
        },
        OperatorToolDescriptor {
            name: LIST_RUNTIME_OPTIONS,
            description: "List selectable Agent/AuthSource/Model runtime options and optional session selection state.",
            required_scope: OperatorScope::SessionsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": { "sessionId": { "type": "string" } }
            }),
        },
        OperatorToolDescriptor {
            name: SET_RUNTIME,
            description: "Update the desired runtime selection for a session with optimistic revision checks.",
            required_scope: OperatorScope::RuntimeSelect,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["sessionId", "expectedRevision", "expectedSelectionRevision", "desired"],
                "properties": {
                    "sessionId": { "type": "string" },
                    "expectedRevision": { "type": "integer" },
                    "expectedSelectionRevision": { "type": "integer" },
                    "desired": rt_sel,
                    "interaction": { "type": "string", "enum": ["seamless"] },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: POLL_EVENTS,
            description: "Poll durable operator events since a sequence cursor and optionally advance principal ack cursor.",
            required_scope: OperatorScope::EventsRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sinceSeq": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "ack": { "type": "boolean" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GET_USAGE,
            description: "Query aggregated token usage statistics and/or live token usage for a session.",
            required_scope: OperatorScope::UsageRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "statistics": { "type": "object" },
                    "sessionId": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELEGATE_SESSION,
            description: "Delegate a subtask from a parent session to a child or existing session.",
            required_scope: OperatorScope::DelegationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["delegate"],
                "properties": {
                    "delegate": {
                        "type": "object",
                        "required": ["parentSessionId", "task"],
                        "properties": {
                            "parentSessionId": { "type": "string" },
                            "task": { "type": "string" },
                            "title": { "type": "string" },
                            "runtimeOptionRef": { "type": "string" },
                            "reasoningEffort": { "type": "string" },
                            "modeId": { "type": "string" },
                            "configValues": { "type": "object", "additionalProperties": { "type": "string" } },
                            "existingSessionId": { "type": "string" },
                            "completionPolicy": { "type": "string", "enum": ["owner_review", "auto_accept"] },
                            "acceptanceCriteria": { "type": "array", "items": { "type": "string" } },
                            "attachments": { "type": "array", "items": { "type": "object" } },
                            "contextRefs": { "type": "array", "items": { "type": "object" } },
                            "mentions": { "type": "array", "items": { "type": "object" } }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GET_TEAM_SNAPSHOT,
            description: "Get the team tasks, executions, inbox events, and tree snapshot rooted at a session.",
            required_scope: OperatorScope::TeamRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["snapshot"],
                "properties": {
                    "snapshot": {
                        "type": "object",
                        "required": ["sessionId"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "afterEventCursor": { "type": "integer" },
                            "taskCursor": { "type": "string" },
                            "executionCursor": { "type": "string" },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GET_SESSION_TREE,
            description: "Read a page of the session ownership tree.",
            required_scope: OperatorScope::TeamRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tree": {
                        "type": "object",
                        "properties": {
                            "parentSessionId": { "type": "string" },
                            "cursor": { "type": "string" },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
                            "includeArchived": { "type": "boolean" }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CONTROL_TEAM_TASK,
            description: "Accept, cancel, or interrupt a delegated team task.",
            required_scope: OperatorScope::DelegationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["control"],
                "properties": {
                    "control": {
                        "type": "object",
                        "required": ["sessionId", "taskId", "action"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "taskId": { "type": "string" },
                            "action": {
                                "type": "object",
                                "required": ["kind"],
                                "properties": {
                                    "kind": { "type": "string", "enum": ["accept", "cancel", "interrupt"] },
                                    "cascade": { "type": "boolean" }
                                }
                            },
                            "expectedRevision": { "type": "integer", "minimum": 0 }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CONTROL_GOAL,
            description: "Mutate or control a session goal (set, edit, pause, resume, complete, cancel).",
            required_scope: OperatorScope::DelegationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["goal"],
                "properties": {
                    "goal": {
                        "type": "object",
                        "required": ["sessionId", "action"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "action": { "type": "string" },
                            "objective": { "type": "string" },
                            "expectedRevision": { "type": "integer", "minimum": 0 },
                            "correlationId": { "type": ["string", "null"] }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: ACKNOWLEDGE_TEAM_EVENTS,
            description: "Acknowledge team inbox events for a session.",
            required_scope: OperatorScope::DelegationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["ack"],
                "properties": {
                    "ack": {
                        "type": "object",
                        "required": ["sessionId", "eventIds"],
                        "properties": {
                            "sessionId": { "type": "string" },
                            "eventIds": { "type": "array", "items": { "type": "string" } }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_PENDING_APPROVALS,
            description: "List pending permission and elicitation requests for one session or all allowed sessions.",
            required_scope: OperatorScope::ApprovalsRead,
            mutating: false,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "properties": { "sessionId": { "type": "string" } }
            }),
        },
        OperatorToolDescriptor {
            name: RESOLVE_PERMISSION,
            description: "Resolve a pending permission request within the principal's approval policy.",
            required_scope: OperatorScope::ApprovalsResolve,
            mutating: true,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "requestId": { "type": "string" },
                    "response": { "type": "string", "enum": ["approve", "always_allow_for_session", "deny"] },
                    "providerResolutionId": { "type": "string" },
                    "note": { "type": "string" },
                    "resolve": { "type": "object" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RESOLVE_ELICITATION,
            description: "Resolve a pending elicitation request within the principal's approval policy.",
            required_scope: OperatorScope::ApprovalsResolve,
            mutating: true,
            exempt_from_rate_limit: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string" },
                    "requestId": { "type": "string" },
                    "action": { "type": "string", "enum": ["accept", "decline", "cancel"] },
                    "answers": { "type": "object" },
                    "resolve": { "type": "object" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_WORKSPACES,
            description: "List projects and workspaces permitted for this operator principal.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({ "type": "object", "properties": {} }),
        },
        OperatorToolDescriptor {
            name: LIST_FILES,
            description: "List files in a workspace directory tree.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["tree"],
                "properties": {
                    "tree": {
                        "type": "object",
                        "required": ["workspaceId", "includeHidden"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "path": { "type": ["string", "null"] },
                            "maxDepth": { "type": ["integer", "null"], "minimum": 1 },
                            "includeHidden": { "type": "boolean" }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: READ_FILE,
            description: "Read file contents from an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["read"],
                "properties": {
                    "read": {
                        "type": "object",
                        "required": ["workspaceId", "path"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "path": { "type": "string" },
                            "maxBytes": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: SEARCH_FILES,
            description: "Search file names or file contents in an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["search"],
                "properties": {
                    "search": {
                        "type": "object",
                        "required": ["workspaceId", "query", "includeContent"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "query": { "type": "string" },
                            "includeContent": { "type": "boolean" },
                            "caseSensitive": { "type": "boolean" },
                            "wholeWord": { "type": "boolean" },
                            "regex": { "type": "boolean" },
                            "limit": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: WRITE_FILE,
            description: "Write file contents inside an allowed workspace.",
            required_scope: OperatorScope::FilesWrite,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["write"],
                "properties": {
                    "write": {
                        "type": "object",
                        "required": ["workspaceId", "path", "content", "createIfMissing"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "path": { "type": "string" },
                            "content": { "type": "string" },
                            "createIfMissing": { "type": "boolean" },
                            "expectedRevision": { "type": "string" },
                            "encoding": { "type": "string", "enum": ["utf8", "utf8_bom", "binary"] },
                            "lineEnding": { "type": "string", "enum": ["none", "lf", "crlf", "mixed"] }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_STATUS,
            description: "Get git working tree status for an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["workspaceId"],
                "properties": { "workspaceId": { "type": "string" } }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_DIFF,
            description: "Get staged or unstaged git diff for a path in an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["diff"],
                "properties": {
                    "diff": {
                        "type": "object",
                        "required": ["workspaceId", "path", "staged"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "path": { "type": "string" },
                            "staged": { "type": "boolean" }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: GIT_LOG,
            description: "Get git commit history for an allowed workspace.",
            required_scope: OperatorScope::WorkbenchRead,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["history"],
                "properties": {
                    "history": {
                        "type": "object",
                        "required": ["workspaceId"],
                        "properties": {
                            "workspaceId": { "type": "string" },
                            "limit": { "type": ["integer", "null"], "minimum": 1 },
                            "beforeCommit": { "type": ["string", "null"] },
                            "refName": { "type": ["string", "null"] },
                            "author": { "type": ["string", "null"] },
                            "query": { "type": ["string", "null"] },
                            "authoredAfterMs": { "type": ["integer", "null"] },
                            "authoredBeforeMs": { "type": ["integer", "null"] }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_AUTOMATIONS,
            description: "List automation graphs in allowed workspaces.",
            required_scope: OperatorScope::AutomationManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["list"],
                "properties": {
                    "list": {
                        "type": "object",
                        "required": ["includeDeleted"],
                        "properties": {
                            "workspaceId": { "type": ["string", "null"] },
                            "status": { "type": ["string", "null"], "enum": ["active", "paused", "archived", null] },
                            "includeDeleted": { "type": "boolean" },
                            "limit": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_AUTOMATION,
            description: "Create an automation graph in an allowed workspace.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "required": ["title", "workspaceRoot", "workspaceMode", "trigger", "nodes", "edges"],
                        "properties": {
                            "title": { "type": "string" },
                            "description": { "type": ["string", "null"] },
                            "projectId": { "type": ["string", "null"] },
                            "workspaceId": { "type": ["string", "null"] },
                            "workspaceRoot": { "type": "string" },
                            "workspaceMode": { "type": "string", "enum": ["current_checkout", "managed_worktree"] },
                            "providerKind": { "type": ["string", "null"] },
                            "providerProfileId": { "type": ["string", "null"] },
                            "trigger": { "type": "object" },
                            "nodes": { "type": "array", "items": { "type": "object" } },
                            "edges": { "type": "array", "items": { "type": "object" } }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_AUTOMATION,
            description: "Update an automation graph's metadata or status.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["update"],
                "properties": {
                    "update": { "type": "object", "required": ["id"] },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: PAUSE_AUTOMATION,
            description: "Pause an automation graph.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["graphId"],
                "properties": {
                    "graphId": { "type": "string" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RESUME_AUTOMATION,
            description: "Resume a paused automation graph.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["graphId"],
                "properties": {
                    "graphId": { "type": "string" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: ARCHIVE_AUTOMATION,
            description: "Archive an automation graph.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["graphId"],
                "properties": {
                    "graphId": { "type": "string" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: RUN_AUTOMATION,
            description: "Start a manual run of an automation graph.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["start"],
                "properties": {
                    "start": {
                        "type": "object",
                        "required": ["graphId", "trigger"],
                        "properties": {
                            "graphId": { "type": "string" },
                            "trigger": { "type": "string", "enum": ["manual", "scheduled_task", "recovery"] }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_AUTOMATION_RUNS,
            description: "List runs of automation graphs in allowed workspaces.",
            required_scope: OperatorScope::AutomationManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["list"],
                "properties": {
                    "list": {
                        "type": "object",
                        "properties": {
                            "graphId": { "type": ["string", "null"] },
                            "status": { "type": ["string", "null"] },
                            "limit": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CANCEL_AUTOMATION_RUN,
            description: "Cancel a running automation graph execution.",
            required_scope: OperatorScope::AutomationManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["cancel"],
                "properties": {
                    "cancel": {
                        "type": "object",
                        "required": ["runId"],
                        "properties": { "runId": { "type": "string" } }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_SCHEDULED_TASKS,
            description: "List scheduled tasks in allowed workspaces.",
            required_scope: OperatorScope::ScheduledManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["list"],
                "properties": {
                    "list": {
                        "type": "object",
                        "required": ["includeDeleted"],
                        "properties": {
                            "workspaceId": { "type": ["string", "null"] },
                            "status": { "type": ["string", "null"], "enum": ["active", "paused", "deleted", null] },
                            "includeDeleted": { "type": "boolean" },
                            "limit": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
        OperatorToolDescriptor {
            name: CREATE_SCHEDULED_TASK,
            description: "Create a scheduled task in an allowed workspace.",
            required_scope: OperatorScope::ScheduledManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["create"],
                "properties": {
                    "create": {
                        "type": "object",
                        "required": ["title", "prompt", "workspaceRoot", "workspaceMode", "providerKind", "schedule"],
                        "properties": {
                            "title": { "type": "string" },
                            "prompt": { "type": "string" },
                            "projectId": { "type": ["string", "null"] },
                            "workspaceId": { "type": ["string", "null"] },
                            "workspaceRoot": { "type": "string" },
                            "workspaceMode": { "type": "string", "enum": ["current_checkout", "managed_worktree"] },
                            "providerKind": { "type": "string" },
                            "providerProfileId": { "type": ["string", "null"] },
                            "schedule": { "type": "object" },
                            "safety": safety,
                            "nextRunAtMs": { "type": ["integer", "null"] }
                        }
                    },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: UPDATE_SCHEDULED_TASK,
            description: "Update a scheduled task.",
            required_scope: OperatorScope::ScheduledManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["update"],
                "properties": {
                    "update": { "type": "object", "required": ["id"] },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: SET_SCHEDULED_TASK_STATUS,
            description: "Set a scheduled task's status (active or paused).",
            required_scope: OperatorScope::ScheduledManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["taskId", "status"],
                "properties": {
                    "taskId": { "type": "string" },
                    "status": { "type": "string", "enum": ["active", "paused"] },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: DELETE_SCHEDULED_TASK,
            description: "Soft-delete a scheduled task.",
            required_scope: OperatorScope::ScheduledManage,
            mutating: true,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["taskId"],
                "properties": {
                    "taskId": { "type": "string" },
                    "idempotencyKey": { "type": "string" }
                }
            }),
        },
        OperatorToolDescriptor {
            name: LIST_SCHEDULED_TASK_RUNS,
            description: "List execution runs of scheduled tasks in allowed workspaces.",
            required_scope: OperatorScope::ScheduledManage,
            mutating: false,
            exempt_from_rate_limit: false,
            input_schema: json!({
                "type": "object",
                "required": ["list"],
                "properties": {
                    "list": {
                        "type": "object",
                        "properties": {
                            "taskId": { "type": ["string", "null"] },
                            "sessionId": { "type": ["string", "null"] },
                            "status": { "type": ["string", "null"] },
                            "limit": { "type": ["integer", "null"], "minimum": 1 }
                        }
                    }
                }
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_config::AgentId;
    use crate::ids::ProviderProfileId;

    #[test]
    fn default_config_is_disabled_and_loopback() {
        let cfg = OperatorConfig::default();
        assert!(!cfg.enabled, "Operator Access must be disabled by default");
        assert_eq!(cfg.listen_host, DEFAULT_OPERATOR_HOST);
        assert_eq!(cfg.listen_port, DEFAULT_OPERATOR_PORT);
        assert!(cfg.validate().is_ok());

        let invalid_public = OperatorConfig {
            enabled: true,
            listen_host: "0.0.0.0".to_string(),
            public_mode: false,
            ..OperatorConfig::default()
        };
        assert!(invalid_public.validate().is_err());

        let missing_hosts_public = OperatorConfig {
            enabled: true,
            listen_host: "0.0.0.0".to_string(),
            public_mode: true,
            ..OperatorConfig::default()
        };
        assert!(missing_hosts_public.validate().is_err());

        let valid_public = OperatorConfig {
            enabled: true,
            listen_host: "0.0.0.0".to_string(),
            public_mode: true,
            allowed_hosts: vec!["vibex.tailnet.ts.net:8766".to_string()],
            ..OperatorConfig::default()
        };
        assert!(valid_public.validate().is_ok());
    }

    #[test]
    fn scopes_round_trip_and_presets_exclude_high_risk_delete() {
        for &scope in OperatorScope::ALL {
            let parsed = OperatorScope::parse(scope.as_str()).expect("scope parses");
            assert_eq!(parsed, scope);
        }
        for preset in [
            OperatorPreset::Observer,
            OperatorPreset::Operator,
            OperatorPreset::Approver,
            OperatorPreset::Admin,
        ] {
            assert!(
                !preset.scopes().contains(&OperatorScope::SessionsDelete),
                "preset {preset:?} must not grant sessions.delete by default"
            );
            assert!(
                !preset.scopes().contains(&OperatorScope::FilesWrite),
                "preset {preset:?} must not grant files.write by default"
            );
        }
    }

    #[test]
    fn workspace_and_agent_allowlists_normalize_and_filter() {
        let principal = OperatorPrincipal {
            principal_id: OperatorPrincipalId::new(),
            display_name: "CI Bot".to_string(),
            scopes: vec![OperatorScope::SessionsRead],
            workspace_allowlist: vec!["/srv/projects/vibex/".to_string()],
            agent_allowlist: vec!["codex".to_string()],
            status: OperatorPrincipalStatus::Active,
            approval_policy: None,
            rate_limit_per_minute: None,
            webhook_url: None,
            has_webhook_secret: false,
            webhook_failures: 0,
            last_acked_seq: 0,
            created_at_ms: 100,
            updated_at_ms: 100,
            expires_at_ms: 999_999,
            token_preview: None,
            can_reveal_secret: false,
        };
        assert!(principal.allows_workspace("/srv/projects/vibex"));
        assert!(principal.allows_workspace("/srv/projects/vibex/crates/core"));
        assert!(!principal.allows_workspace("/srv/projects/vibex-other"));
        assert!(!principal.allows_workspace("/srv/projects/vibex/../secret"));
        assert!(principal.allows_agent("codex"));
        assert!(!principal.allows_agent("claude-code"));
    }

    #[test]
    fn tool_registry_schemas_match_request_dtos() {
        let registry = operator_tool_registry();
        assert_eq!(registry.len(), 49);

        let session_id = VibexSessionId::new();
        let continue_sample = serde_json::json!({
            "continueTurn": { "sessionId": session_id }
        });
        let parsed_continue: OperatorContinueTurnToolRequest =
            serde_json::from_value(continue_sample).expect("continueTurn schema matches DTO");
        assert_eq!(parsed_continue.continue_turn.session_id, session_id);

        let set_runtime_sample = serde_json::json!({
            "sessionId": session_id,
            "expectedRevision": 1,
            "expectedSelectionRevision": 2,
            "desired": SessionRuntimeSelection::provider(
                AgentId::parse("codex").unwrap(),
                ProviderProfileId::new(),
                "gpt-5"
            )
        });
        let parsed_rt: OperatorSetRuntimeToolRequest =
            serde_json::from_value(set_runtime_sample).expect("set_runtime schema matches DTO");
        let converted = parsed_rt.into_runtime_request("fallback-key".to_string());
        assert_eq!(converted.expected_revision, 1);
        assert_eq!(converted.expected_selection_revision, 2);
        assert_eq!(converted.idempotency_key, "fallback-key");

        for descriptor in &registry {
            assert_eq!(descriptor.input_schema["type"], "object");
            assert!(
                descriptor.input_schema.get("properties").is_some(),
                "tool {} must expose properties in input_schema",
                descriptor.name
            );
        }
    }
}
